//! Device backends and sessions.
//!
//! A backend implements what its device can do; everything else has a default. The gesture and
//! typing defaults are built on the primitives `send_touches` and `send_key`, so a pure-Rust
//! backend (Android over adb, say) only implements primitives. A backend that can do better
//! natively (the Swift simulator backend's `tap`, for example) overrides the gesture.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use crate::app_files::{AppContainer, AppFileEntry};
use crate::camera::{CameraFeedReport, CameraSource};
use crate::keyboard::keystrokes_for;
use crate::locale::{DeviceLocale, LocaleChange};
use crate::model::*;
use crate::orientation::DeviceOrientation;
use crate::settings::*;
use crate::user_defaults::DomainContents;

tokio::task_local! {
    /// The cancellation token of the tool call running on this task, if any. Gestures watch it
    /// so that a cancelled call lifts its fingers instead of leaving them on the screen.
    static CALL_CANCELLATION: CancellationToken;

    /// A resolved recipient for this call, including its nested batches and approval waits.
    /// Only narrows dispatch. The usual permissions, holds and approval still apply.
    static RECIPIENT: Recipient;
}

/// One tool operation, or one replay. A successful stop can retire its running
/// registration. Only the backend that stopped it may pass its successor to
/// this operation. Other calls, picks and receipts keep their original tokens.
#[derive(Clone)]
pub(crate) struct Recipient {
    id: String,
    registration: Arc<std::sync::Mutex<String>>,
}

impl Recipient {
    pub(crate) fn new(id: String, registration: String) -> Self {
        Self {
            id,
            registration: Arc::new(std::sync::Mutex::new(registration)),
        }
    }

    fn token(&self) -> std::sync::MutexGuard<'_, String> {
        self.registration
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn snapshot(&self) -> (String, String) {
        (self.id.clone(), self.token().clone())
    }

    pub(crate) async fn during<F: Future>(self, work: F) -> F::Output {
        RECIPIENT.scope(self, work).await
    }
}

/// Keep every session opened by this call on the same device presence.
pub async fn with_registration<F: Future>(id: &str, registration: &str, future: F) -> F::Output {
    Recipient::new(id.to_owned(), registration.to_owned())
        .during(future)
        .await
}

pub(crate) fn selected_recipient() -> Option<Recipient> {
    RECIPIENT.try_with(Clone::clone).ok()
}

pub(crate) fn recipient() -> Option<(String, String)> {
    RECIPIENT.try_with(Recipient::snapshot).ok()
}

/// A backend calls this after a verified stop with the new registration it
/// issued for those very same files. Never acquire a successor by ID lookup.
pub fn stopped_registration(id: &str, previous: &str, next: String) -> DeviceResult<()> {
    let Some(selected) = selected_recipient() else {
        return Ok(());
    };
    let mut token = selected.token();
    if selected.id != id || token.as_str() != previous || next.is_empty() {
        return Err(DeviceError::DeviceNotFound(id.into()));
    }
    *token = next;
    Ok(())
}

/// Backends that start a stopped device must check the selected registration
/// again at the transition to starting, after any queued work.
pub fn expected_registration(id: &str) -> DeviceResult<Option<String>> {
    match recipient() {
        Some((selected, _)) if selected != id => Err(DeviceError::DeviceNotFound(id.into())),
        Some((_, registration)) => Ok(Some(registration)),
        None => Ok(None),
    }
}

/// Runs `future` with `token` as the call's cancellation token (see [`pause`]).
pub async fn with_cancellation<F: Future>(token: CancellationToken, future: F) -> F::Output {
    CALL_CANCELLATION.scope(token, future).await
}

/// The current call's token, if the task runs inside [`with_cancellation`].
pub fn current_cancellation() -> Option<CancellationToken> {
    CALL_CANCELLATION.try_with(|token| token.clone()).ok()
}

/// Sleeps, or returns `DeviceError::Cancelled` as soon as the current call is cancelled.
pub async fn pause(duration: Duration) -> DeviceResult<()> {
    match current_cancellation() {
        Some(token) => tokio::select! {
            _ = tokio::time::sleep(duration) => Ok(()),
            _ = token.cancelled() => Err(DeviceError::Cancelled),
        },
        None => {
            tokio::time::sleep(duration).await;
            Ok(())
        }
    }
}

/// Sleeps until `deadline`, or returns `DeviceError::Cancelled` when the call is cancelled.
pub async fn pause_until(deadline: tokio::time::Instant) -> DeviceResult<()> {
    let now = tokio::time::Instant::now();
    if deadline <= now {
        // Behind schedule: still give the cancellation a chance.
        return match current_cancellation() {
            Some(token) if token.is_cancelled() => Err(DeviceError::Cancelled),
            _ => Ok(()),
        };
    }
    pause(deadline - now).await
}

/// Interval between finger moves in synthesised gestures, about one display frame.
pub const MOVE_INTERVAL: Duration = Duration::from_millis(16);

/// Largest distance, in points, between two consecutive touch updates of a stroke.
pub const STROKE_SPACING: f64 = 4.0;

/// The `Moved` updates of a stroke along `path`: when each is due after the touch begins, and
/// where. Every vertex of the path is included, segments are cut into pieces no longer than
/// [`STROKE_SPACING`], and time is spread by distance so the finger moves at a steady speed.
/// A path that does not move holds still for `duration` and then ends where it began.
pub fn stroke_samples(path: &[Point], duration: Duration) -> Vec<(Duration, Point)> {
    let Some(&first) = path.first() else {
        return Vec::new();
    };
    let total: f64 = path.windows(2).map(|pair| distance(pair[0], pair[1])).sum();
    if total <= f64::EPSILON {
        return vec![(duration, first)];
    }
    let mut samples = Vec::new();
    let mut travelled = 0.0;
    for pair in path.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let length = distance(from, to);
        if length <= f64::EPSILON {
            continue;
        }
        let pieces = (length / STROKE_SPACING).ceil().max(1.0) as u32;
        for piece in 1..=pieces {
            let fraction = piece as f64 / pieces as f64;
            let at = travelled + length * fraction;
            samples.push((
                duration.mul_f64((at / total).min(1.0)),
                lerp(from, to, fraction),
            ));
        }
        travelled += length;
    }
    samples
}

/// The shortest time a stroke along `path` may take and still be drawn as given: 1.5 ms for each
/// point of distance and 60 ms for each corner. A straight line (two points) has no minimum, so
/// flicks stay fast.
pub fn stroke_min_duration(path: &[Point]) -> Duration {
    if path.len() < 3 {
        return Duration::ZERO;
    }
    let total: f64 = path.windows(2).map(|pair| distance(pair[0], pair[1])).sum();
    let corners = (path.len() - 2) as f64;
    Duration::from_secs_f64((total * 1.5 + corners * 60.0) / 1000.0)
}

fn distance(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

/// Advice for one visible control. The device session never executes the advice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapDecision {
    Choose(u32),
    Ask,
    Wait,
    Plan,
    Disabled,
    Unavailable,
    RateLimited,
}

/// How text is put into the focused field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypingRoute {
    /// Keystrokes, and whatever else the device needs for text they cannot make.
    #[default]
    Auto,
    /// Inserted from inside the app, on a simulator whose operator listed the app.
    Direct,
    /// Replace the whole field in the same in-app edit that checks whether it may type.
    DirectReplace,
    /// Keystrokes only.
    Keys,
}

/// The process and focused field checked for one automatic replacement.
/// Pass the opaque focus value back to the device without displaying or recording it.
pub struct ReplacementTarget {
    pub process_id: i32,
    pub focus: String,
}

/// An open connection to one running device.
#[async_trait]
pub trait DeviceSession: Send + Sync {
    fn device(&self) -> DeviceDescriptor;

    /// Local identity of the AVD directory for an emulator. Never shown in tool output.
    fn emulator_generation(&self) -> Option<String> {
        None
    }

    fn capabilities(&self) -> Capabilities;

    /// Display geometry, when the device has a display stream.
    fn display_info(&self) -> Option<DisplayInfo> {
        None
    }

    /// A cheap token that changes when the display draws new content, when available.
    fn display_change_token(&self) -> Option<u64> {
        None
    }

    /// How long the display has shown the same picture, when the backend can tell. Nothing on
    /// it can have moved for that long.
    fn display_still_for(&self) -> Option<Duration> {
        None
    }

    /// How long ago the last `ui_tree` asked the app for its elements, after any wait for a touch
    /// to take effect. A display that has been still for longer shows what that read found.
    fn ui_tree_age(&self) -> Option<Duration> {
        None
    }

    /// The process of the app that was in front for the last `ui_tree` read, when the backend can
    /// tell: the app whose elements it read or, when the read found another process's window
    /// over the app the backend launched, such as the system's permission question, that app.
    /// A launch compares it with the process it started, instead of asking which app is in front.
    fn ui_tree_process_id(&self) -> Option<i32> {
        None
    }

    /// How the device is held. Coordinates stay in the native orientation regardless.
    fn orientation(&self) -> DeviceOrientation {
        DeviceOrientation::Portrait
    }

    /// How the device is held right now, asked of the device itself. Some backends only learn
    /// of a turn made by someone else when asked, so `orientation` can lag behind this.
    async fn current_orientation(&self) -> DeviceResult<DeviceOrientation> {
        Ok(self.orientation())
    }

    /// Turns the device to `orientation` and returns once it has taken it.
    async fn rotate_to(&self, _orientation: DeviceOrientation) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("rotation".into()))
    }

    async fn screenshot(&self, _request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        Err(DeviceError::Unsupported("screenshots".into()))
    }

    // MARK: Touch primitives

    /// How many times a person sent input to this device themselves, on the mirror or from a
    /// paired browser. It only grows. Agents' input does not count.
    fn person_input_count(&self) -> u64 {
        0
    }

    /// A touch is coming, but its place is still being worked out. A backend that needs a moment
    /// before its first touch can start on that now. It returns at once and sends no input.
    fn prepare_for_input(&self) {}

    /// Single-finger primitive. A gesture is `Began`, any number of `Moved`, then `Ended`.
    async fn send_touch(&self, _phase: TouchPhase, _at: Point) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("touch input".into()))
    }

    /// Every finger whose state changed, delivered together. The default handles finger 0
    /// through `send_touch`; a multi-touch backend overrides it.
    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        if touches.iter().any(|touch| touch.finger != 0) {
            return Err(DeviceError::Unsupported("multi-touch input".into()));
        }
        for touch in touches {
            self.send_touch(touch.phase, touch.location).await?;
        }
        Ok(())
    }

    // MARK: Gestures

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        hold_touch(self, at, Duration::from_millis(60)).await
    }

    async fn long_press(&self, at: Point, duration: Duration) -> DeviceResult<()> {
        hold_touch(self, at, duration).await
    }

    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        drag_touch(self, from, to, duration).await
    }

    /// One unbroken stroke through every point of `path`, at a steady speed over `duration`.
    /// Consecutive touch updates are at most [`STROKE_SPACING`] points apart, so a drawing app
    /// sees the curve the agent meant.
    async fn stroke(&self, path: &[Point], duration: Duration) -> DeviceResult<()> {
        let Some(&first) = path.first() else {
            return Err(DeviceError::OperationFailed(
                "A stroke needs at least one point.".into(),
            ));
        };
        let samples = stroke_samples(path, duration);
        let last = samples.last().map(|sample| sample.1).unwrap_or(first);
        self.send_touch(TouchPhase::Began, first).await?;
        let start = tokio::time::Instant::now();
        let moved = async {
            for (offset, point) in samples {
                pause_until(start + offset).await?;
                self.send_touch(TouchPhase::Moved, point).await?;
            }
            Ok(())
        };
        if let Err(error) = moved.await {
            let _ = self.send_touch(TouchPhase::Cancelled, last).await;
            return Err(error);
        }
        self.send_touch(TouchPhase::Ended, last).await
    }

    /// Two quick taps, close enough together for the system to see one double tap.
    async fn double_tap(&self, at: Point) -> DeviceResult<()> {
        hold_touch(self, at, Duration::from_millis(40)).await?;
        pause(Duration::from_millis(80)).await?;
        hold_touch(self, at, Duration::from_millis(40)).await
    }

    /// Two fingers on either side of `center` move apart (`scale` > 1, zoom in) or together.
    async fn pinch(&self, center: Point, scale: f64, duration: Duration) -> DeviceResult<()> {
        if !self.capabilities().contains(Capabilities::MULTI_TOUCH) {
            return Err(DeviceError::Unsupported(
                "multi-touch gestures such as pinch".into(),
            ));
        }
        let screen = self.display_info().map(|info| info.point_size());
        let path = PinchPath::new(center, scale, screen);
        self.send_touches(&path.touches(TouchPhase::Began, 0.0))
            .await?;
        let steps = step_count(duration);
        for step in 1..=steps {
            let moved = async {
                pause(MOVE_INTERVAL).await?;
                self.send_touches(&path.touches(TouchPhase::Moved, step as f64 / steps as f64))
                    .await
            };
            if let Err(error) = moved.await {
                let _ = self
                    .send_touches(&path.touches(TouchPhase::Cancelled, 1.0))
                    .await;
                return Err(error);
            }
        }
        self.send_touches(&path.touches(TouchPhase::Ended, 1.0))
            .await
    }

    /// Press, hold, move along `path`, pause, release: what drag and drop and list reordering
    /// need. A straight drag is a path of two points.
    async fn drag(&self, path: &[Point], hold: Duration, duration: Duration) -> DeviceResult<()> {
        let Some(&first) = path.first() else {
            return Err(DeviceError::OperationFailed(
                "A drag needs at least one point.".into(),
            ));
        };
        let samples = stroke_samples(path, duration);
        let last = samples.last().map(|sample| sample.1).unwrap_or(first);
        self.send_touch(TouchPhase::Began, first).await?;
        let moved = async {
            if !hold.is_zero() {
                pause(hold).await?;
            }
            let start = tokio::time::Instant::now();
            for (offset, point) in samples {
                pause_until(start + offset).await?;
                self.send_touch(TouchPhase::Moved, point).await?;
            }
            // Let the drop target notice the finger before it lifts.
            pause(Duration::from_millis(150)).await
        };
        if let Err(error) = moved.await {
            let _ = self.send_touch(TouchPhase::Cancelled, last).await;
            return Err(error);
        }
        self.send_touch(TouchPhase::Ended, last).await
    }

    // MARK: Keyboard and buttons

    async fn send_key(&self, _key: HidKey, _phase: KeyPhase) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("keyboard input".into()))
    }

    /// Presses and releases one key with its modifiers held.
    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        let mut held = Vec::new();
        let mut keys = keystroke.modifiers.keys();
        keys.push(keystroke.key);
        for key in keys {
            if let Err(error) = self.send_key(key, KeyPhase::Down).await {
                for key in held.iter().rev() {
                    let _ = self.send_key(*key, KeyPhase::Up).await;
                }
                return Err(error);
            }
            held.push(key);
        }
        for key in held.iter().rev() {
            self.send_key(*key, KeyPhase::Up).await?;
        }
        Ok(())
    }

    /// Refuse a known unsupported automatic replacement before the caller clears the field.
    /// This check sends no input. The edit itself may still fail.
    async fn check_auto_replacement(&self, _text: &str) -> DeviceResult<()> {
        Ok(())
    }

    /// Return the app and field that can accept a replacement in one edit, or use the
    /// ordinary keyboard path. Reject unsupported input before either path sends anything.
    async fn auto_replacement_target(&self, text: &str) -> DeviceResult<Option<ReplacementTarget>> {
        self.check_auto_replacement(text).await?;
        Ok(None)
    }

    /// Recheck the process and focus at dispatch. Never fall back to deletion or typing.
    async fn replace_text_in_app(
        &self,
        _text: &str,
        _target: ReplacementTarget,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("in-app replacement".into()))
    }

    /// Types into whatever has keyboard focus.
    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        let Some(strokes) = keystrokes_for(text) else {
            return Err(DeviceError::Unsupported(
                "typing characters outside the US keyboard layout".into(),
            ));
        };
        for stroke in strokes {
            self.press(stroke).await?;
        }
        Ok(())
    }

    /// Types with the route a caller asked for. A device without a route of its own types
    /// normally unless direct typing was asked for.
    async fn type_text_routed(&self, text: &str, route: TypingRoute) -> DeviceResult<()> {
        match route {
            TypingRoute::Direct | TypingRoute::DirectReplace => Err(DeviceError::Unsupported(
                "direct typing outside an iOS or iPadOS simulator".into(),
            )),
            TypingRoute::Auto | TypingRoute::Keys => self.type_text(text).await,
        }
    }

    async fn replace_text(&self, _text: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("replacing focused text".into()))
    }

    async fn ime_action(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("the keyboard action".into()))
    }

    async fn ime_layout(&self) -> DeviceResult<KeyboardLayout> {
        Err(DeviceError::Unsupported("the keyboard layout".into()))
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(format!(
            "the {} button",
            button.raw_name()
        )))
    }

    /// The system Back: Android's Back key, a TV's Menu button. A device that has no such key
    /// (an iPhone, where Back is a button in the app) does not support it.
    async fn system_back(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("a system Back key".into()))
    }

    /// Hides the on-screen keyboard when the device can do that without the app's help (Android
    /// can). A device that cannot says so and leaves the tool to look for the keyboard's own
    /// keys in the UI tree.
    async fn hide_keyboard(&self) -> DeviceResult<KeyboardDismissal> {
        Err(DeviceError::Unsupported("hiding the keyboard".into()))
    }

    /// Shows the on-screen keyboard of a simulator if it is hidden, and hides it if it shows.
    async fn toggle_keyboard(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "showing and hiding the keyboard".into(),
        ))
    }

    async fn has_recent_keyboard(&self) -> DeviceResult<bool> {
        Err(DeviceError::Unsupported(
            "checking the simulator keyboard language".into(),
        ))
    }

    async fn reset_recent_keyboard(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "resetting the simulator keyboard language".into(),
        ))
    }

    /// Presses `button`, holds it for `duration`, then releases it. A watch's side button held
    /// for about 2 s shows the power-off sheet.
    async fn hold_button(&self, button: HardwareButton, _duration: Duration) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(format!(
            "holding the {} button",
            button.raw_name()
        )))
    }

    /// Turns the Digital Crown by `amount` crown units over `duration`; positive moves a list
    /// toward its end.
    async fn rotate_crown(&self, _amount: f64, _duration: Duration) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("the Digital Crown".into()))
    }

    /// The posture of a foldable device, and which display it shows.
    async fn posture_state(&self) -> DeviceResult<PostureState> {
        Err(DeviceError::Unsupported("folding".into()))
    }

    /// Folds or unfolds a foldable to a posture or a hinge angle; returns once the display that
    /// goes with it is lit.
    async fn fold(&self, _request: FoldRequest) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("folding".into()))
    }

    /// Control Center, Notification Center and Spotlight are opened with the edge swipes a
    /// finger would use, on devices without a Home button. The rest are unsupported.
    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        let Some(size) = self.display_info().map(|info| info.point_size()) else {
            return Err(DeviceError::Unsupported(action.raw_name().into()));
        };
        let (from, to) = match action {
            SystemAction::ControlCenter => (
                Point::new(size.width - 24.0, 1.0),
                Point::new(size.width - 24.0, size.height * 0.4),
            ),
            SystemAction::NotificationCenter => (
                Point::new(size.width * 0.3, 1.0),
                Point::new(size.width * 0.3, size.height * 0.6),
            ),
            SystemAction::Spotlight => (
                Point::new(size.width / 2.0, size.height * 0.4),
                Point::new(size.width / 2.0, size.height * 0.6),
            ),
            SystemAction::Shake | SystemAction::ToggleMute => {
                return Err(DeviceError::Unsupported(action.raw_name().into()));
            }
        };
        self.swipe(from, to, Duration::from_millis(300)).await
    }

    // MARK: Inspection

    /// Accessibility tree of what is on screen. The root covers the whole display.
    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        Err(DeviceError::Unsupported("reading the UI tree".into()))
    }

    async fn accessibility_hit(&self, _at: Point) -> DeviceResult<Option<UiElement>> {
        Err(DeviceError::Unsupported("accessibility hit testing".into()))
    }

    /// Fresh tree for locating a gesture target. A backend may narrow its hit tests on
    /// an unchanged screen. Observations and waits always use the full `ui_tree`.
    async fn ui_tree_for_target(&self) -> DeviceResult<UiElement> {
        self.ui_tree().await
    }

    /// What the app in front lists itself, without web pages and other processes' windows. Enough
    /// to find a known element, which then needs a live hit test. Never publish this as a
    /// snapshot, use it for arbitrary selectors, or wait for new content with it.
    async fn native_tap_tree(&self) -> DeviceResult<Option<UiElement>> {
        Ok(None)
    }

    /// Optional host-configured choice service. Direct gestures never use it.
    async fn choose_tap(&self, _intent: &str, _controls: &[String]) -> TapDecision {
        TapDecision::Disabled
    }

    /// Frontmost accessibility node at a native display point when supported.
    async fn hit_test(&self, _point: Point) -> DeviceResult<Option<UiElement>> {
        Ok(None)
    }

    // MARK: Apps

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        Err(DeviceError::Unsupported("listing apps".into()))
    }

    /// Bundle identifiers (package names on Android) of the apps running now.
    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        Err(DeviceError::Unsupported("telling which apps run".into()))
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        Err(DeviceError::Unsupported(
            "reading the foreground app".into(),
        ))
    }

    /// Launches the app and returns its process identifier when the backend knows it.
    async fn launch_app(
        &self,
        _bundle_id: &str,
        _options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        Err(DeviceError::Unsupported("launching apps".into()))
    }

    async fn terminate_app(&self, _bundle_id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("terminating apps".into()))
    }

    /// Installs the `.app` bundle, `.ipa` or `.apk` at `path`.
    async fn install_app(&self, _path: &Path) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("installing apps".into()))
    }

    async fn uninstall_app(&self, _bundle_id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("removing apps".into()))
    }

    async fn clear_app_data(&self, _bundle_id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("clearing app data".into()))
    }

    async fn open_url(&self, _url: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("opening URLs".into()))
    }

    /// Copies the app's data container into `directory` and returns where it is.
    async fn download_app_data(
        &self,
        _bundle_id: &str,
        _directory: &Path,
    ) -> DeviceResult<PathBuf> {
        Err(DeviceError::Unsupported("downloading app data".into()))
    }

    // MARK: Diagnostics

    /// Crash reports and other diagnostic files, newest first.
    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        Err(DeviceError::Unsupported("crash reports".into()))
    }

    /// The report as the system wrote it (`.ips` JSON or plain text).
    async fn read_diagnostic_report(&self, _id: &str) -> DeviceResult<Vec<u8>> {
        Err(DeviceError::Unsupported("crash reports".into()))
    }

    /// Log lines from the last `interval`, oldest first, at most `limit` of the newest.
    async fn recent_logs(
        &self,
        _filter: &LogFilter,
        _interval: Duration,
        _limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        Err(DeviceError::Unsupported("device logs".into()))
    }

    // MARK: Settings and location

    /// What the device's settings are now; a field it cannot report is `None`.
    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        Err(DeviceError::Unsupported("reading settings".into()))
    }

    /// Which settings and location calls this device can do, and why not for the others. The
    /// default infers it from `settings()` and the capabilities: a field with a value is
    /// supported, a missing one is not.
    async fn settings_support(&self) -> DeviceSettingsSupport {
        let supports_location = self.capabilities().contains(Capabilities::LOCATION);
        if !self.capabilities().contains(Capabilities::SETTINGS) {
            let mut support = DeviceSettingsSupport::none("This device cannot change settings.");
            if supports_location {
                support.set(SettingKey::SimulatedLocation, SettingSupport::Supported);
            }
            return support;
        }
        match self.settings().await {
            Ok(state) => DeviceSettingsSupport::inferred(&state, supports_location),
            Err(error) => {
                let mut support = DeviceSettingsSupport::none(format!(
                    "The device's settings could not be read: {error}"
                ));
                if supports_location {
                    support.set(SettingKey::SimulatedLocation, SettingSupport::Supported);
                }
                support
            }
        }
    }

    async fn apply_setting(&self, _setting: DeviceSetting) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("changing settings".into()))
    }

    /// Tells the device it is at `location`; `None` gives it its own location back and stops a
    /// route.
    async fn set_simulated_location(&self, _location: Option<GeoLocation>) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("simulating a location".into()))
    }

    /// Moves the device along `route` at `speed` metres per second, until it is replaced or
    /// cleared.
    async fn play_route(&self, _route: &[GeoLocation], _speed: f64) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("simulating a location".into()))
    }

    // MARK: App actions

    /// Delivers a remote notification to the app, as if a push server had sent it. `payload` is
    /// the JSON a server would send, already checked against the push rules.
    async fn send_push_notification(&self, _payload: &[u8], _bundle_id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "sending push notifications".into(),
        ))
    }

    /// Grants, refuses or forgets an app's access to a service. `None` means every app and is
    /// accepted only with [`PermissionChange::Reset`]. The device may quit the app.
    async fn change_permission(
        &self,
        _change: PermissionChange,
        _service: PrivacyService,
        _bundle_id: Option<&str>,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("changing permissions".into()))
    }

    /// Makes the status bar show exactly `status_bar`: a field it leaves `None` goes back to the
    /// real value. `None` removes every override.
    async fn set_status_bar_override(
        &self,
        _status_bar: Option<&StatusBarOverride>,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("overriding the status bar".into()))
    }

    /// Empties the device's keychain.
    async fn reset_keychain(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("resetting the keychain".into()))
    }

    // MARK: Simulator camera

    /// Makes the camera of apps launched with it show `source`, also in apps already running;
    /// `None` turns it off, so they see black.
    async fn list_app_permissions(
        &self,
        _bundle_id: Option<&str>,
    ) -> DeviceResult<serde_json::Value> {
        Err(DeviceError::Unsupported("listing permissions".into()))
    }

    async fn set_ca_debug(&self, _option: &str, _enabled: bool) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "setting a Core Animation debug option".into(),
        ))
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "simulating a memory warning".into(),
        ))
    }

    async fn device_utility(&self, _request: &DeviceUtility) -> DeviceResult<String> {
        Err(DeviceError::Unsupported("device controls".into()))
    }

    /// Makes something reach the device from outside, such as a call or a text message.
    async fn send_emulator_event(&self, event: &EmulatorEvent) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(event.unsupported_feature().into()))
    }

    async fn add_media(&self, _paths: &[String]) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("importing media".into()))
    }

    async fn paste_text(&self, _text: &str, _insert: bool) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("pasting text".into()))
    }

    // MARK: Clipboard

    /// Why the device's clipboard cannot be reached, in a sentence for a person.
    fn clipboard_unavailable(&self) -> Option<String> {
        Some("Tether cannot reach this device's clipboard.".into())
    }

    /// The text on the device's clipboard, empty when it holds none.
    async fn clipboard_text(&self) -> DeviceResult<String> {
        Err(DeviceError::Unsupported("reading the clipboard".into()))
    }

    /// Puts `text` on the device's clipboard without pasting it.
    async fn set_clipboard_text(&self, _text: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("writing the clipboard".into()))
    }

    /// Presses Copy, or Cut, on the device and returns what that put on its clipboard, never
    /// what was there before; `None` when nothing was copied.
    async fn copy_selection(&self, _cut: bool) -> DeviceResult<Option<String>> {
        Err(DeviceError::Unsupported("copying".into()))
    }

    /// The text on the device's pasteboard (clipboard on Android), or `None` when it holds none.
    async fn pasteboard_text(&self) -> DeviceResult<Option<String>> {
        Err(DeviceError::Unsupported("reading the pasteboard".into()))
    }

    // MARK: Emulator snapshots

    /// The snapshots of a running Android emulator, newest first, without its Quick Boot state.
    async fn list_emulator_snapshots(
        &self,
    ) -> DeviceResult<Vec<crate::snapshot::EmulatorSnapshot>> {
        Err(DeviceError::Unsupported("snapshots".into()))
    }

    /// Saves the running emulator's state under `name`, which must be free.
    async fn save_emulator_snapshot(
        &self,
        _name: &str,
    ) -> DeviceResult<crate::snapshot::EmulatorSnapshot> {
        Err(DeviceError::Unsupported("snapshots".into()))
    }

    /// Puts the emulator back in the state of the snapshot with this name or id, discarding
    /// the state it is in.
    async fn load_emulator_snapshot(&self, _name: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("snapshots".into()))
    }

    /// Deletes the snapshot with this name or id.
    async fn delete_emulator_snapshot(&self, _name: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("snapshots".into()))
    }

    async fn get_camera_feed(&self) -> DeviceResult<CameraFeedReport> {
        Err(DeviceError::Unsupported(
            "reading the simulator camera".into(),
        ))
    }

    async fn set_camera_mirror(&self, _mirror: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("setting camera mirroring".into()))
    }

    async fn list_cameras(&self) -> DeviceResult<Vec<crate::camera::MacCamera>> {
        Err(DeviceError::Unsupported("listing Mac cameras".into()))
    }

    async fn set_camera_feed(
        &self,
        _source: Option<&CameraSource>,
    ) -> DeviceResult<CameraFeedReport> {
        Err(DeviceError::Unsupported("the simulator camera".into()))
    }

    /// Launches the app with the camera, which only takes effect in a new process.
    async fn launch_app_with_camera(
        &self,
        _bundle_id: &str,
        _options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        Err(DeviceError::Unsupported("the simulator camera".into()))
    }

    // MARK: User defaults

    /// What an installed app has saved in its preferences: its own domain first, then each app
    /// group the device can find for it. `None` reads them all; a name reads only that domain and
    /// fails when the app has no such domain.
    async fn user_defaults(
        &self,
        _bundle_id: &str,
        _domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        Err(DeviceError::Unsupported(
            "reading an app's preferences".into(),
        ))
    }

    /// Saves `value` (JSON as described in [`crate::user_defaults`]) under `key`, replacing what
    /// was there whatever its type. `None` is the app's own domain.
    async fn set_user_default(
        &self,
        _bundle_id: &str,
        _domain: Option<&str>,
        _key: &str,
        _value: &serde_json::Value,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported(
            "changing an app's preferences".into(),
        ))
    }

    /// Deletes `key` and says whether it was there.
    async fn remove_user_default(
        &self,
        _bundle_id: &str,
        _domain: Option<&str>,
        _key: &str,
    ) -> DeviceResult<bool> {
        Err(DeviceError::Unsupported(
            "changing an app's preferences".into(),
        ))
    }

    // MARK: Language and region

    /// The language and region the device is set to now.
    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        Err(DeviceError::Unsupported("reading the language".into()))
    }

    /// Sets the device's language and region and restarts what has to restart to show them.
    /// Apps launched afterwards use them; the report says what else the device did.
    async fn set_locale(&self, _locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        Err(DeviceError::Unsupported("changing the language".into()))
    }

    // MARK: App files

    /// The files and folders directly inside `path` (relative to the container, already
    /// checked; empty is the container itself), in no particular order. Fails when the app is
    /// not installed, has no such container, or `path` is not a folder.
    async fn list_app_files(
        &self,
        _bundle_id: &str,
        _container: &AppContainer,
        _path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        Err(DeviceError::Unsupported("listing an app's files".into()))
    }

    /// What is at `path`, or `None` when nothing is. A link is described, not followed.
    async fn app_file_info(
        &self,
        _bundle_id: &str,
        _container: &AppContainer,
        _path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        Err(DeviceError::Unsupported("reading an app's files".into()))
    }

    /// Copies the file at `path` to `destination` on this Mac (replacing what is there), at most
    /// `limit` bytes of it, and returns how many bytes were copied. Fails for a folder, and for
    /// a path whose real location, links followed, is outside the container.
    async fn pull_app_file(
        &self,
        _bundle_id: &str,
        _container: &AppContainer,
        _path: &str,
        _destination: &Path,
        _limit: Option<u64>,
    ) -> DeviceResult<u64> {
        Err(DeviceError::Unsupported("reading an app's files".into()))
    }

    /// Copies the file `source` on this Mac to `path`, replacing a file there and creating the
    /// folders above it. Fails when `path` is a folder or its real location, links followed, is
    /// outside the container.
    async fn push_app_file(
        &self,
        _bundle_id: &str,
        _container: &AppContainer,
        _path: &str,
        _source: &Path,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("writing an app's files".into()))
    }
}

/// Finger 0 down at `at`, held for `duration` and lifted: what [`DeviceSession::tap`] and
/// [`DeviceSession::long_press`] do unless a session has a better way.
pub async fn hold_touch<S: DeviceSession + ?Sized>(
    session: &S,
    at: Point,
    duration: Duration,
) -> DeviceResult<()> {
    session.send_touch(TouchPhase::Began, at).await?;
    if let Err(error) = pause(duration).await {
        let _ = session.send_touch(TouchPhase::Cancelled, at).await;
        return Err(error);
    }
    session.send_touch(TouchPhase::Ended, at).await
}

/// Finger 0 from `from` to `to` over `duration`: what [`DeviceSession::swipe`] does unless a
/// session has a better way.
pub async fn drag_touch<S: DeviceSession + ?Sized>(
    session: &S,
    from: Point,
    to: Point,
    duration: Duration,
) -> DeviceResult<()> {
    session.send_touch(TouchPhase::Began, from).await?;
    if let Err(error) = move_finger(session, from, to, duration, std::convert::identity).await {
        let _ = session.send_touch(TouchPhase::Cancelled, to).await;
        return Err(error);
    }
    session.send_touch(TouchPhase::Ended, to).await
}

pub(crate) async fn controlled_swipe(
    session: &dyn DeviceSession,
    from: Point,
    to: Point,
    duration: Duration,
) -> DeviceResult<()> {
    let check = || match current_cancellation() {
        Some(token) if token.is_cancelled() => Err(DeviceError::Cancelled),
        _ => Ok(()),
    };
    check()?;
    match session.send_touch(TouchPhase::Began, from).await {
        Err(DeviceError::Unsupported(_)) => {
            check()?;
            return session.swipe(from, to, duration).await;
        }
        result => result?,
    }
    let movement = async {
        move_finger(session, from, to, duration, |elapsed| {
            1.0 - (1.0 - elapsed).powi(3)
        })
        .await?;
        pause(Duration::from_millis(150)).await?;
        check()
    };
    if let Err(error) = movement.await {
        let _ = session.send_touch(TouchPhase::Cancelled, to).await;
        return Err(error);
    }
    session.send_touch(TouchPhase::Ended, to).await
}

/// Moves finger 0 from `from` to `to` over `duration`, in steps of [`MOVE_INTERVAL`].
async fn move_finger<S: DeviceSession + ?Sized>(
    session: &S,
    from: Point,
    to: Point,
    duration: Duration,
    progress: fn(f64) -> f64,
) -> DeviceResult<()> {
    let steps = step_count(duration);
    for step in 1..=steps {
        pause(MOVE_INTERVAL).await?;
        session
            .send_touch(
                TouchPhase::Moved,
                lerp(from, to, progress(step as f64 / steps as f64)),
            )
            .await?;
    }
    Ok(())
}

fn step_count(duration: Duration) -> u32 {
    ((duration.as_secs_f64() / MOVE_INTERVAL.as_secs_f64()) as u32).max(2)
}

fn lerp(from: Point, to: Point, progress: f64) -> Point {
    Point::new(
        from.x + (to.x - from.x) * progress,
        from.y + (to.y - from.y) * progress,
    )
}

/// Where the two fingers of a pinch go: on a horizontal line through `center`, from
/// `start_radius` to `end_radius` away from it, kept on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinchPath {
    pub center: Point,
    pub start_radius: f64,
    pub end_radius: f64,
}

impl PinchPath {
    /// Fingers never come closer than this to each other's side of the centre.
    pub const MIN_RADIUS: f64 = 12.0;
    /// And stay at least this far inside the screen edges.
    pub const EDGE_MARGIN: f64 = 4.0;

    pub fn new(center: Point, scale: f64, screen: Option<Size>) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let (base, max_radius) = match screen {
            Some(size) => {
                let room =
                    (center.x - Self::EDGE_MARGIN).min(size.width - Self::EDGE_MARGIN - center.x);
                (
                    (size.width.min(size.height) * 0.2).max(Self::MIN_RADIUS),
                    room.max(Self::MIN_RADIUS),
                )
            }
            None => (100.0, f64::INFINITY),
        };
        // The middle of the movement sits at `base`, so zooming in and out by the same factor
        // cover the same distances in opposite directions.
        let factor = scale.sqrt();
        let clamp = |radius: f64| radius.clamp(Self::MIN_RADIUS, max_radius);
        Self {
            center,
            start_radius: clamp(base / factor),
            end_radius: clamp(base * factor),
        }
    }

    pub fn radius_at(&self, progress: f64) -> f64 {
        self.start_radius + (self.end_radius - self.start_radius) * progress
    }

    pub fn touches(&self, phase: TouchPhase, progress: f64) -> [TouchPoint; 2] {
        let radius = self.radius_at(progress);
        [
            TouchPoint::new(0, phase, Point::new(self.center.x - radius, self.center.y)),
            TouchPoint::new(1, phase, Point::new(self.center.x + radius, self.center.y)),
        ]
    }
}

/// A source of devices of one kind: the Swift app's registry, Android over adb…
#[async_trait]
pub trait DeviceBackend: Send + Sync {
    /// Current devices. With `refresh`, ask the platform now instead of answering from a cache.
    async fn devices(&self, refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>>;

    /// How much runs on this Mac and what stops the next start, for `tether status`. None when
    /// the backend does not count it.
    async fn capacity(&self) -> Option<serde_json::Value> {
        None
    }

    /// The simulators and emulators that run on this Mac, for `tether shutdown --all`. None when
    /// the backend cannot tell which ones this Tether started.
    async fn running_devices(&self) -> Option<Vec<RunningDevice>> {
        None
    }

    /// Shuts down a device this Tether started, while it is still the one `registration` names.
    /// One that somebody uses is refused, unless `use_id` names that very use
    /// ([`RunningDevice::use_id`]), which then ends first.
    async fn shutdown_started(
        &self,
        _id: &str,
        _registration: &str,
        _use_id: Option<&str>,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("shutting down".into()))
    }

    /// Why nothing that fills this Mac's disk may begin now, for the caller to read; None while
    /// there is room, or when the backend keeps none free.
    async fn disk_shortage(&self) -> Option<String> {
        None
    }

    /// Returns once the device is booted and ready for `open_session`.
    async fn boot(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("booting".into()))
    }

    async fn services_match(
        &self,
        _id: &str,
        _profile: &str,
        _running: bool,
    ) -> DeviceResult<bool> {
        Err(DeviceError::Unsupported("simulator service tiers".into()))
    }

    async fn boot_with_services(&self, _id: &str, _profile: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("simulator service tiers".into()))
    }

    /// Starts a stopped Android emulator without its saved state (a cold boot) and returns once
    /// it is ready. Other devices have no saved state to leave out.
    async fn cold_boot(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("cold booting".into()))
    }

    async fn shutdown(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("shutting down".into()))
    }

    /// The shared session for a booted device. Every caller must get the same session for the
    /// same device (the app's mirror window and the agent drive one connection), so a backend
    /// caches what it opens.
    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>>;

    /// Opaque identity of one continuous registration. Reading the inventory must
    /// never require opening a screen or sending a command to an unselected device.
    /// Only backends without registrations return `Ok(None)`. If an owner
    /// disappears during lookup, report the error so approval cannot fall
    /// back to an ordinary lookup by ID.
    async fn device_registration(&self, _id: &str) -> DeviceResult<Option<String>> {
        Ok(None)
    }

    /// A registration narrows a paired browser's target to one device presence.
    /// It never replaces the usual device, approval or session checks.
    async fn review_check(&self, _id: &str, _registration: &str) -> Option<ReviewCheck> {
        None
    }

    /// Check the registration again inside the backend before opening the device.
    async fn open_registered_session(
        &self,
        id: &str,
        _registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        Err(DeviceError::DeviceNotFound(id.into()))
    }

    /// Only open the emulator that created a saved review. A backend unable to
    /// check its installation before connecting must decline the request.
    async fn open_emulator_session(
        &self,
        id: &str,
        _generation: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        Err(DeviceError::DeviceNotFound(id.into()))
    }

    /// Creates a simulator called `name` of the device type `model` (a name such as
    /// "iPhone 17 Pro" or an identifier) on the runtime `os_version` names ("26.3"), or the
    /// newest runtime that fits when `None`. The new device is shut down. `temporary` marks it as
    /// one an agent made for its own session, which the host records so it can be deleted after a
    /// crash.
    async fn create_simulator(
        &self,
        _name: &str,
        _model: &str,
        _os_version: Option<&str>,
        _temporary: bool,
    ) -> DeviceResult<DeviceDescriptor> {
        Err(DeviceError::Unsupported("creating simulators".into()))
    }

    /// Changes the name a simulator or an emulator is listed under; its id stays. Works whether
    /// it is running or not.
    async fn rename_device(&self, _id: &str, _name: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("renaming devices".into()))
    }

    /// Copies a shut-down Apple simulator into the same device set with a fresh id.
    async fn clone_simulator(&self, _id: &str, _name: &str) -> DeviceResult<DeviceDescriptor> {
        Err(DeviceError::Unsupported("cloning simulators".into()))
    }

    /// Resets a shut-down Apple simulator's contents and settings, keeping its id.
    async fn erase_simulator(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("erasing simulators".into()))
    }

    /// Deletes the device and everything on it. The caller shuts it down first.
    async fn delete_device(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("deleting devices".into()))
    }

    /// Erases a stopped Android emulator's apps and data, keeping the emulator and its
    /// settings. Refuses a running one.
    async fn wipe_device_data(&self, _id: &str) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("wiping data".into()))
    }

    /// Starts a stopped simulator again after a restart: slim or full as `slim` says, or, left
    /// out, the way it ran before (the same slim choice or fleet service tier). A backend without
    /// such choices starts it as `boot` does.
    /// With `remember`, `slim` becomes the way Tether starts the simulator from then on: the
    /// person chose it (in the browser page), not an agent.
    async fn boot_as(&self, id: &str, _slim: Option<bool>, _remember: bool) -> DeviceResult<()> {
        self.boot(id).await
    }

    /// Refuses what `boot_as` would refuse because of `slim`, for a caller about to shut the
    /// simulator down first.
    async fn check_boot_as(&self, _id: &str, _slim: Option<bool>) -> DeviceResult<()> {
        Ok(())
    }

    /// The installed simulator runtime images and whether each has a shared cache on this Mac.
    /// Reads only.
    async fn simulator_runtimes(&self) -> DeviceResult<Vec<SimulatorRuntimeCache>> {
        Err(DeviceError::Unsupported("simulator runtimes".into()))
    }

    /// Builds the shared cache of the runtime `runtime_id` names and returns its status after.
    /// Only one build runs per runtime: a second call while one runs waits for it. Takes minutes.
    async fn build_shared_cache(&self, _runtime_id: &str) -> DeviceResult<SimulatorRuntimeCache> {
        Err(DeviceError::Unsupported("building a shared cache".into()))
    }

    /// The device types and runtimes `create_simulator` can use here. Reads only.
    async fn simulator_catalog(&self) -> DeviceResult<SimulatorCatalog> {
        Err(DeviceError::Unsupported(
            "listing simulator device types".into(),
        ))
    }

    /// A stopped Android emulator's settings, read from its files.
    async fn emulator_configuration(&self, _id: &str) -> DeviceResult<EmulatorConfiguration> {
        Err(DeviceError::Unsupported("editing emulators".into()))
    }

    /// Writes a stopped Android emulator's settings for its next start. Refuses a running one
    /// and a change of its storage.
    async fn configure_emulator(
        &self,
        _id: &str,
        _configuration: &EmulatorConfiguration,
    ) -> DeviceResult<()> {
        Err(DeviceError::Unsupported("editing emulators".into()))
    }

    /// Copies a stopped Android emulator, apps and data, under `name` and the AVD ID made from
    /// it. Refuses a running one and a taken AVD ID; never overwrites anything.
    async fn duplicate_emulator(&self, _id: &str, _name: &str) -> DeviceResult<DeviceDescriptor> {
        Err(DeviceError::Unsupported("duplicating emulators".into()))
    }
}

/// Merges every backend's devices and resolves what an agent typed to one of them.
pub struct DeviceRegistry {
    backends: Vec<Arc<dyn DeviceBackend>>,
}

impl DeviceRegistry {
    pub fn new(backends: Vec<Arc<dyn DeviceBackend>>) -> Self {
        Self { backends }
    }

    /// Devices of every backend, in backend order. A backend that fails is left out.
    pub async fn devices(&self, refresh: bool) -> Vec<DeviceDescriptor> {
        let mut all = Vec::new();
        for backend in &self.backends {
            if let Ok(devices) = backend.devices(refresh).await {
                all.extend(devices);
            }
        }
        all
    }

    /// The first backend's answer to [`DeviceBackend::capacity`].
    pub async fn capacity(&self) -> Option<serde_json::Value> {
        for backend in &self.backends {
            if let Some(capacity) = backend.capacity().await {
                return Some(capacity);
            }
        }
        None
    }

    /// The first backend's answer to [`DeviceBackend::running_devices`].
    pub async fn running_devices(&self) -> Option<Vec<RunningDevice>> {
        for backend in &self.backends {
            if let Some(devices) = backend.running_devices().await {
                return Some(devices);
            }
        }
        None
    }

    pub async fn shutdown_started(
        &self,
        id: &str,
        registration: &str,
        use_id: Option<&str>,
    ) -> DeviceResult<()> {
        self.backend_owning(id)
            .await?
            .shutdown_started(id, registration, use_id)
            .await
    }

    /// The first backend's answer to [`DeviceBackend::disk_shortage`].
    pub async fn disk_shortage(&self) -> Option<String> {
        for backend in &self.backends {
            if let Some(shortage) = backend.disk_shortage().await {
                return Some(shortage);
            }
        }
        None
    }

    // Discovery tolerates incomplete inventories. A pinned action cannot
    // prove uniqueness if one of the providers failed to report.
    async fn unique_owner(
        &self,
        id: &str,
        refresh: bool,
    ) -> DeviceResult<Option<(usize, DeviceDescriptor)>> {
        let key = id.to_lowercase();
        let mut owner = None;
        for (index, backend) in self.backends.iter().enumerate() {
            for device in backend.devices(refresh).await? {
                if device.id.to_lowercase() == key {
                    if owner.is_some() {
                        return Err(conflicting_id());
                    }
                    owner = Some((index, device));
                }
            }
        }
        Ok(owner.filter(|(_, device)| device.id == id))
    }

    /// Finds one device, the way `DeviceRegistry.resolve` does in Swift:
    ///
    /// - `None` or blank: the only booted device.
    /// - Otherwise a device id (ignoring case), or a device name. When several devices share a
    ///   name, the single booted one wins.
    pub async fn resolve(&self, query: Option<&str>) -> DeviceResult<DeviceDescriptor> {
        let mut all = self.devices(false).await;
        if all.is_empty() {
            all = self.devices(true).await;
        }
        resolve_in(&all, query)
    }

    /// The device registered under exactly `id`, of any kind. Only for a caller that checks the
    /// kind itself: [`crate::tools::ToolSession`]'s pinned device lets a real phone through only
    /// while this Mac's lab says the session's lease holds it.
    pub async fn exact_device(&self, id: &str) -> Option<DeviceDescriptor> {
        let (_, device) = self.unique_owner(id, false).await.ok()??;
        Some(device)
    }

    /// [`Self::exact_virtual_device`] for a caller that must tell a device that is gone (none)
    /// from one the Mac could not list just now (an error). Asks the backends again.
    pub async fn listed_virtual_device(&self, id: &str) -> DeviceResult<Option<DeviceDescriptor>> {
        let device = self.unique_owner(id, true).await?;
        Ok(device
            .map(|(_, device)| device)
            .filter(|device| matches!(device.kind, DeviceKind::Simulator | DeviceKind::Emulator)))
    }

    pub async fn exact_virtual_device(&self, id: &str) -> Option<DeviceDescriptor> {
        let (_, device) = self.unique_owner(id, false).await.ok()??;
        matches!(device.kind, DeviceKind::Simulator | DeviceKind::Emulator).then_some(device)
    }

    pub async fn boot(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.boot(id).await
    }

    pub(crate) async fn services_match(
        &self,
        id: &str,
        profile: &str,
        running: bool,
    ) -> DeviceResult<bool> {
        self.backend_owning(id)
            .await?
            .services_match(id, profile, running)
            .await
    }

    pub(crate) async fn boot_with_services(&self, id: &str, profile: &str) -> DeviceResult<()> {
        self.backend_owning(id)
            .await?
            .boot_with_services(id, profile)
            .await
    }

    pub async fn cold_boot(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.cold_boot(id).await
    }

    pub async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.shutdown(id).await
    }

    pub async fn session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        if let Some((selected, registration)) = recipient() {
            if selected != id {
                return Err(DeviceError::DeviceNotFound(id.into()));
            }
            return self.registered_session(id, &registration).await;
        }
        self.backend_owning(id).await?.open_session(id).await
    }

    /// Capture registrations before resolving a set of recipients. Read each
    /// inventory once and exclude conflicting IDs, including case aliases.
    pub(crate) async fn device_registrations(&self) -> DeviceResult<HashMap<String, String>> {
        let mut owners = HashMap::new();
        for backend in &self.backends {
            for device in backend.devices(false).await? {
                owners
                    .entry(device.id.to_lowercase())
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some((backend, device)));
            }
        }
        let mut result = HashMap::new();
        for (backend, device) in owners.into_values().flatten() {
            if device.is_booted()
                && let Ok(Some(token)) = backend.device_registration(&device.id).await
                && !token.is_empty()
            {
                result.insert(device.id, token);
            }
        }
        Ok(result)
    }

    pub async fn device_registration(&self, id: &str) -> Option<String> {
        self.registration_for(id, false).await
    }

    /// A script may start the device it selected while stopped. A comparison
    /// or a failure receipt still requires a running registration.
    pub(crate) async fn selection_registration(&self, id: &str) -> Option<String> {
        self.registration_for(id, true).await
    }

    async fn registration_for(&self, id: &str, allow_stopped: bool) -> Option<String> {
        let (index, device) = self.unique_owner(id, false).await.ok()??;
        if !(device.is_booted() || (allow_stopped && device.state == DeviceState::Shutdown)) {
            return None;
        }
        self.backends[index]
            .device_registration(id)
            .await
            .ok()?
            .filter(|token| !token.is_empty())
    }

    /// The device shown in a question must still be the one selected.
    pub(crate) async fn call_registration(
        &self,
        device: &DeviceDescriptor,
    ) -> DeviceResult<Option<String>> {
        let missing = || DeviceError::DeviceNotFound(device.id.clone());
        let (index, current) = self
            .unique_owner(&device.id, false)
            .await?
            .ok_or_else(missing)?;
        if &current != device {
            return Err(missing());
        }
        let token = self.backends[index].device_registration(&device.id).await?;
        if token.as_ref().is_some_and(String::is_empty) {
            return Err(missing());
        }
        Ok(token)
    }

    pub(crate) async fn check_recipient(&self, device: &DeviceDescriptor) -> DeviceResult<()> {
        if let Some((selected, registration)) = recipient()
            && (selected != device.id
                || self.call_registration(device).await?.as_ref() != Some(&registration))
        {
            return Err(DeviceError::DeviceNotFound(device.id.clone()));
        }
        Ok(())
    }

    pub(crate) async fn review_check(&self, id: &str, registration: &str) -> Option<ReviewCheck> {
        self.backend_owning(id)
            .await
            .ok()?
            .review_check(id, registration)
            .await
    }

    pub(crate) async fn registered_session(
        &self,
        id: &str,
        registration: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.backend_owning(id)
            .await?
            .open_registered_session(id, registration)
            .await
    }

    pub(crate) async fn emulator_session(
        &self,
        id: &str,
        generation: &str,
    ) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.backend_owning(id)
            .await?
            .open_emulator_session(id, generation)
            .await
    }

    /// Creates a simulator with the first backend that makes them.
    pub async fn create_simulator(
        &self,
        name: &str,
        model: &str,
        os_version: Option<&str>,
        temporary: bool,
    ) -> DeviceResult<DeviceDescriptor> {
        for backend in &self.backends {
            match backend
                .create_simulator(name, model, os_version, temporary)
                .await
            {
                Err(DeviceError::Unsupported(_)) => continue,
                other => return other,
            }
        }
        Err(DeviceError::BackendUnavailable(
            "This Mac has no simulators to create devices in.".into(),
        ))
    }

    pub async fn rename_device(&self, id: &str, name: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.rename_device(id, name).await
    }

    pub async fn clone_simulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        self.backend_owning(id)
            .await?
            .clone_simulator(id, name)
            .await
    }

    pub async fn erase_simulator(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.erase_simulator(id).await
    }

    pub async fn delete_device(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.delete_device(id).await
    }

    pub async fn wipe_device_data(&self, id: &str) -> DeviceResult<()> {
        self.backend_owning(id).await?.wipe_device_data(id).await
    }

    pub async fn emulator_configuration(&self, id: &str) -> DeviceResult<EmulatorConfiguration> {
        self.backend_owning(id)
            .await?
            .emulator_configuration(id)
            .await
    }

    pub async fn configure_emulator(
        &self,
        id: &str,
        configuration: &EmulatorConfiguration,
    ) -> DeviceResult<()> {
        self.backend_owning(id)
            .await?
            .configure_emulator(id, configuration)
            .await
    }

    pub async fn duplicate_emulator(&self, id: &str, name: &str) -> DeviceResult<DeviceDescriptor> {
        self.backend_owning(id)
            .await?
            .duplicate_emulator(id, name)
            .await
    }

    pub async fn boot_as(&self, id: &str, slim: Option<bool>, remember: bool) -> DeviceResult<()> {
        self.backend_owning(id)
            .await?
            .boot_as(id, slim, remember)
            .await
    }

    pub(crate) async fn check_boot_as(&self, id: &str, slim: Option<bool>) -> DeviceResult<()> {
        self.backend_owning(id).await?.check_boot_as(id, slim).await
    }

    /// The runtime images of every backend that has simulators.
    pub async fn simulator_runtimes(&self) -> DeviceResult<Vec<SimulatorRuntimeCache>> {
        let mut all = Vec::new();
        let mut supported = false;
        for backend in &self.backends {
            match backend.simulator_runtimes().await {
                Err(DeviceError::Unsupported(_)) => continue,
                Err(other) => return Err(other),
                Ok(runtimes) => {
                    supported = true;
                    all.extend(runtimes);
                }
            }
        }
        if !supported {
            return Err(DeviceError::Unsupported("simulator runtimes".into()));
        }
        Ok(all)
    }

    /// Builds a runtime's shared cache with the backend that lists the runtime.
    pub async fn build_shared_cache(
        &self,
        runtime_id: &str,
    ) -> DeviceResult<SimulatorRuntimeCache> {
        for backend in &self.backends {
            match backend.simulator_runtimes().await {
                Ok(runtimes) if runtimes.iter().any(|runtime| runtime.id == runtime_id) => {
                    return backend.build_shared_cache(runtime_id).await;
                }
                _ => continue,
            }
        }
        Err(DeviceError::OperationFailed(format!(
            "No installed simulator runtime is called {runtime_id}."
        )))
    }

    /// The catalog of the first backend that makes simulators, as `create_simulator` uses it.
    pub async fn simulator_catalog(&self) -> DeviceResult<SimulatorCatalog> {
        for backend in &self.backends {
            match backend.simulator_catalog().await {
                Err(DeviceError::Unsupported(_)) => continue,
                other => return other,
            }
        }
        Err(DeviceError::Unsupported(
            "listing simulator device types".into(),
        ))
    }

    async fn backend_owning(&self, id: &str) -> DeviceResult<Arc<dyn DeviceBackend>> {
        // Lookup and dispatch can see different inventories. Recheck uniqueness
        // on the snapshot used for dispatch, including a refresh on a cache miss.
        for refresh in [false, true] {
            if let Some((index, _)) = self.unique_owner(id, refresh).await? {
                return Ok(self.backends[index].clone());
            }
        }
        Err(DeviceError::DeviceNotFound(id.to_owned()))
    }
}

/// A simulator or emulator that runs on this Mac, as `tether shutdown --all` lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RunningDevice {
    pub id: String,
    pub name: String,
    /// "iOS 26.3".
    pub os: String,
    /// Names this start of the device when this Tether started it. None for one that something
    /// else started, which Tether never shuts down by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration: Option<String>,
    /// Who or what uses it now, to follow its name: "held by an agent". None when nobody does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<String>,
    /// Names the use that `used_by` describes, so that ending it never ends the next one. No key to
    /// anybody's session. None when nobody uses the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_id: Option<String>,
}

/// Synchronously recheck a registration after an operation that could have outlived it.
pub type ReviewCheck = Arc<dyn Fn() -> bool + Send + Sync>;

fn conflicting_id() -> DeviceError {
    DeviceError::OperationFailed(
        "More than one device reports this ID. Resolve the conflict before continuing.".into(),
    )
}

/// The resolution rule on a fixed list (see [`DeviceRegistry::resolve`]).
pub fn resolve_in(all: &[DeviceDescriptor], query: Option<&str>) -> DeviceResult<DeviceDescriptor> {
    let query = query.map(|q| q.trim_matches(' ')).filter(|q| !q.is_empty());
    let Some(query) = query else {
        let booted: Vec<&DeviceDescriptor> = all.iter().filter(|d| d.is_booted()).collect();
        return match booted.as_slice() {
            [only] => Ok((*only).clone()),
            _ => Err(DeviceError::NoDeviceSelected {
                booted: booted.iter().map(|d| d.name.clone()).collect(),
            }),
        };
    };
    let lowered = query.to_lowercase();
    let mut ids = all.iter().filter(|d| d.id.to_lowercase() == lowered);
    if let Some(by_id) = ids.next() {
        if ids.next().is_some() {
            return Err(conflicting_id());
        }
        return Ok(by_id.clone());
    }
    let by_name: Vec<&DeviceDescriptor> = all
        .iter()
        .filter(|d| d.name.to_lowercase() == lowered)
        .collect();
    if let [only] = by_name.as_slice() {
        return Ok((*only).clone());
    }
    let booted: Vec<&&DeviceDescriptor> = by_name.iter().filter(|d| d.is_booted()).collect();
    if let [only] = booted.as_slice() {
        return Ok((**only).clone());
    }
    if by_name.is_empty() {
        return Err(DeviceError::DeviceNotFound(query.to_owned()));
    }
    Err(DeviceError::AmbiguousDevice {
        query: query.to_owned(),
        matches: by_name
            .iter()
            .map(|d| format!("{} ({}) {}", d.name, d.os_version, d.id))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct ScrollProbe {
        fail: Option<TouchPhase>,
        cancel_on_begin: bool,
        contacts: std::sync::Mutex<Vec<(TouchPhase, Point, tokio::time::Instant)>>,
        flings: std::sync::Mutex<usize>,
    }

    #[async_trait]
    impl DeviceSession for ScrollProbe {
        fn device(&self) -> DeviceDescriptor {
            device("test", "Test phone", DeviceState::Booted)
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::TOUCH
        }

        async fn send_touch(&self, phase: TouchPhase, point: Point) -> DeviceResult<()> {
            self.contacts
                .lock()
                .unwrap()
                .push((phase, point, tokio::time::Instant::now()));
            if self.cancel_on_begin && phase == TouchPhase::Began {
                current_cancellation().unwrap().cancel();
            }
            if self.fail == Some(phase) {
                Err(DeviceError::Unsupported("touch".into()))
            } else {
                Ok(())
            }
        }

        async fn swipe(&self, _: Point, _: Point, _: Duration) -> DeviceResult<()> {
            *self.flings.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_controlled_scroll_rests_before_lift_and_cancels_during_that_rest() {
        let start = Point::new(20.0, 90.0);
        let end = Point::new(20.0, 10.0);
        for cancel in [false, true] {
            let probe = ScrollProbe::default();
            let token = CancellationToken::new();
            if cancel {
                let trigger = token.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    trigger.cancel();
                });
            }
            let result = with_cancellation(
                token,
                controlled_swipe(&probe, start, end, Duration::from_millis(60)),
            )
            .await;
            let touches = probe.contacts.lock().unwrap();
            assert_eq!(touches[0].0, TouchPhase::Began);
            assert_eq!(touches[0].1, start);
            let moved = touches[touches.len() - 2];
            let last = touches.last().unwrap();
            assert_eq!((moved.0, moved.1), (TouchPhase::Moved, end));
            assert_eq!(last.1, end);
            if cancel {
                assert_eq!(result, Err(DeviceError::Cancelled));
                assert_eq!(last.0, TouchPhase::Cancelled);
            } else {
                result.unwrap();
                assert_eq!(last.0, TouchPhase::Ended);
                assert!(last.2 - moved.2 >= Duration::from_millis(150));
            }
            assert_eq!(*probe.flings.lock().unwrap(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_search_drag_slows_before_it_stops_in_both_axes() {
        for (start, end) in [
            (Point::new(200.0, 600.0), Point::new(200.0, 200.0)),
            (Point::new(100.0, 400.0), Point::new(300.0, 400.0)),
        ] {
            let probe = ScrollProbe::default();
            controlled_swipe(&probe, start, end, Duration::from_millis(400))
                .await
                .unwrap();
            let contacts = probe.contacts.lock().unwrap();
            let strides = contacts
                .windows(2)
                .map(|pair| distance(pair[0].1, pair[1].1))
                .collect::<Vec<_>>();
            assert!(strides.windows(2).all(|pair| pair[0] > pair[1]));
            assert!(strides[strides.len() - 2] < 0.1);
            assert_eq!(contacts.last().unwrap().1, end);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_before_contact_or_fallback_never_sends_a_swipe() {
        for cancel_on_begin in [true, false] {
            let probe = ScrollProbe {
                fail: Some(TouchPhase::Began),
                cancel_on_begin,
                ..Default::default()
            };
            let token = CancellationToken::new();
            if !cancel_on_begin {
                token.cancel();
            }
            let result = with_cancellation(
                token,
                controlled_swipe(
                    &probe,
                    Point::new(10.0, 40.0),
                    Point::new(10.0, 5.0),
                    Duration::from_millis(80),
                ),
            )
            .await;
            assert_eq!(result, Err(DeviceError::Cancelled));
            assert_eq!(
                probe.contacts.lock().unwrap().len(),
                usize::from(cancel_on_begin)
            );
            assert_eq!(*probe.flings.lock().unwrap(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_an_unsupported_initial_contact_falls_back_to_a_swipe() {
        for phase in [TouchPhase::Began, TouchPhase::Moved, TouchPhase::Ended] {
            let probe = ScrollProbe {
                fail: Some(phase),
                ..Default::default()
            };
            let result = controlled_swipe(
                &probe,
                Point::new(10.0, 40.0),
                Point::new(10.0, 5.0),
                Duration::from_millis(80),
            )
            .await;
            assert_eq!(result.is_ok(), phase == TouchPhase::Began);
            assert_eq!(
                *probe.flings.lock().unwrap(),
                usize::from(phase == TouchPhase::Began)
            );
            if phase == TouchPhase::Moved {
                assert_eq!(
                    probe.contacts.lock().unwrap().last().unwrap().0,
                    TouchPhase::Cancelled
                );
            }
        }
    }

    fn device(id: &str, name: &str, state: DeviceState) -> DeviceDescriptor {
        DeviceDescriptor {
            id: id.into(),
            name: name.into(),
            kind: DeviceKind::Simulator,
            platform: DevicePlatform::Ios,
            os_version: "26.3".into(),
            model_name: "iPhone".into(),
            model_identifier: None,
            state,
            backend_id: "fake".into(),
            unavailability_reason: None,
            simulator: Default::default(),
        }
    }

    #[tokio::test]
    async fn conflicting_device_ids_block_selection_and_dispatch() {
        struct Source(&'static str);
        #[async_trait]
        impl DeviceBackend for Source {
            async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
                Ok(vec![device(self.0, "Tablet", DeviceState::Shutdown)])
            }

            async fn boot(&self, _: &str) -> DeviceResult<()> {
                Ok(())
            }

            async fn open_session(&self, _: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
                unreachable!()
            }
        }

        for also in ["ID", "id"] {
            let registry =
                DeviceRegistry::new(vec![Arc::new(Source("ID")), Arc::new(Source(also))]);
            assert!(registry.exact_virtual_device("ID").await.is_none());
            assert!(registry.boot("ID").await.is_err());
            assert!(registry.resolve(Some("ID")).await.is_err());
        }
        let registry = DeviceRegistry::new(vec![Arc::new(Source("ID")), Arc::new(Source("other"))]);
        assert_eq!(registry.resolve(Some("id")).await.unwrap().id, "ID");
        registry.boot("ID").await.unwrap();
    }

    #[tokio::test]
    async fn missing_provider_cannot_prove_a_device_id_is_unique() {
        struct Inventory(bool);
        #[async_trait]
        impl DeviceBackend for Inventory {
            async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
                if self.0 {
                    return Err(DeviceError::OperationFailed("offline".into()));
                }
                Ok(vec![device("A", "Phone", DeviceState::Booted)])
            }
            async fn open_session(&self, _: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
                unreachable!()
            }
        }

        for offline_first in [true, false] {
            let registry = DeviceRegistry::new(vec![
                Arc::new(Inventory(offline_first)),
                Arc::new(Inventory(!offline_first)),
            ]);
            assert_eq!(registry.devices(false).await.len(), 1);
            assert!(registry.exact_virtual_device("A").await.is_none());
            assert!(registry.backend_owning("A").await.is_err());
        }
    }

    #[test]
    fn resolve_rules() {
        let devices = vec![
            device("A", "Phone", DeviceState::Booted),
            device("B", "Phone", DeviceState::Shutdown),
            device("C", "Tablet", DeviceState::Shutdown),
            device("D", "Twin", DeviceState::Shutdown),
            device("E", "Twin", DeviceState::Shutdown),
        ];
        assert_eq!(resolve_in(&devices, None).unwrap().id, "A");
        assert_eq!(resolve_in(&devices, Some("  ")).unwrap().id, "A");
        assert_eq!(resolve_in(&devices, Some("c")).unwrap().id, "C");
        assert_eq!(resolve_in(&devices, Some("tablet")).unwrap().id, "C");
        assert_eq!(
            resolve_in(&devices, Some("phone")).unwrap().id,
            "A",
            "the booted one wins"
        );
        assert_eq!(
            resolve_in(&devices, Some("twin")).unwrap_err().to_string(),
            "\"twin\" matches more than one device: Twin (26.3) D, Twin (26.3) E. Use the device id."
        );
        assert_eq!(
            resolve_in(&devices, Some("nope")).unwrap_err().to_string(),
            "No device matches \"nope\"."
        );

        let none: Vec<DeviceDescriptor> = vec![device("C", "Tablet", DeviceState::Shutdown)];
        assert_eq!(
            resolve_in(&none, None).unwrap_err().to_string(),
            "No device is booted. Boot one first."
        );
        let two = vec![
            device("A", "One", DeviceState::Booted),
            device("B", "Two", DeviceState::Booted),
        ];
        assert_eq!(
            resolve_in(&two, None).unwrap_err().to_string(),
            "More than one device is booted (One, Two). Say which one."
        );
    }

    #[test]
    fn strokes_are_finely_and_evenly_spaced() {
        let path = [
            Point::new(10.0, 10.0),
            Point::new(110.0, 10.0),
            Point::new(110.0, 13.0),
            Point::new(10.0, 210.0),
        ];
        let duration = Duration::from_millis(900);
        let samples = stroke_samples(&path, duration);
        let mut previous = (Duration::ZERO, path[0]);
        for sample in &samples {
            assert!(
                distance(previous.1, sample.1) <= STROKE_SPACING + 1e-9,
                "{previous:?} -> {sample:?}"
            );
            assert!(sample.0 >= previous.0, "time never goes backwards");
            previous = *sample;
        }
        // Every vertex is visited, the stroke ends on the last point at the full duration.
        for vertex in &path[1..] {
            assert!(
                samples.iter().any(|(_, p)| distance(*p, *vertex) < 1e-9),
                "{vertex:?}"
            );
        }
        assert_eq!(samples.last().unwrap(), &(duration, path[3]));
        // Steady speed: time per point is the same on a long and a short segment.
        let total: f64 = path.windows(2).map(|w| distance(w[0], w[1])).sum();
        let mut travelled = 0.0;
        let mut last = path[0];
        for (offset, point) in &samples {
            travelled += distance(last, *point);
            last = *point;
            let expected = duration.as_secs_f64() * travelled / total;
            assert!((offset.as_secs_f64() - expected).abs() < 1e-6);
        }
        // A long, fast stroke still keeps its spacing.
        let long = stroke_samples(
            &[Point::new(0.0, 0.0), Point::new(0.0, 2000.0)],
            Duration::from_millis(100),
        );
        assert_eq!(long.len(), 500);
        // A stroke that does not move holds still.
        assert_eq!(
            stroke_samples(&[Point::new(5.0, 5.0)], duration),
            vec![(duration, Point::new(5.0, 5.0))]
        );
    }

    #[test]
    fn pinch_paths_stay_on_screen_and_scale() {
        let screen = Some(Size::new(402.0, 874.0));
        let zoom_in = PinchPath::new(Point::new(201.0, 437.0), 2.0, screen);
        assert!(zoom_in.end_radius > zoom_in.start_radius);
        assert!((zoom_in.end_radius / zoom_in.start_radius - 2.0).abs() < 1e-9);
        let zoom_out = PinchPath::new(Point::new(201.0, 437.0), 0.5, screen);
        assert!(zoom_out.end_radius < zoom_out.start_radius);
        assert!(
            (zoom_out.start_radius - zoom_in.end_radius).abs() < 1e-9,
            "symmetric around the base"
        );

        // Near an edge the radius is clamped so both fingers stay on screen.
        let edge = PinchPath::new(Point::new(30.0, 437.0), 4.0, screen);
        for progress in [0.0, 0.5, 1.0] {
            for touch in edge.touches(TouchPhase::Moved, progress) {
                assert!(
                    touch.location.x >= 0.0 && touch.location.x <= 402.0,
                    "{touch:?}"
                );
            }
        }
        // A nonsense scale does not move the fingers.
        let still = PinchPath::new(Point::new(100.0, 100.0), f64::NAN, screen);
        assert_eq!(still.end_radius, still.start_radius);
    }
}
