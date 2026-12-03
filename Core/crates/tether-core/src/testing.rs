//! An in-memory backend for tests, mirroring `TetherCoreTesting`'s `FakeBackend`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;

use crate::device::{DeviceBackend, DeviceSession};
use crate::model::*;
use crate::orientation::DeviceOrientation;

/// A 1×1 PNG. The fake reports the sizes a real screenshot would have.
pub const TINY_PNG: [u8; 68] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00,
    0x00, 0x05, 0x00, 0x01, 0x7A, 0x5E, 0xAB, 0x3F, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];

/// The sample `.ips` crash report (same as the Swift fake's).
pub const SAMPLE_CRASH_REPORT: &str = concat!(
    r#"{"app_name":"NotesDemo","timestamp":"2026-12-03 10:15:00.00 +0800","app_version":"1.2","bundleID":"com.example.Notes","bug_type":"309","os_version":"iPhone OS 26.3 (23D127)","name":"NotesDemo"}"#,
    "\n",
    r#"{"procName":"NotesDemo","bundleInfo":{"CFBundleIdentifier":"com.example.Notes","CFBundleShortVersionString":"1.2"},"exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP","codes":"0x0000000000000001, 0x0000000100a3c2f4"},"termination":{"indicator":"Trace/BPT trap: 5"},"faultingThread":0,"threads":[{"triggered":true,"queue":"com.apple.main-thread","frames":[{"imageIndex":0,"symbol":"NoteStore.load(id:)","symbolLocation":212,"sourceFile":"NoteStore.swift","sourceLine":42},{"imageIndex":0,"symbol":"NoteListView.body.getter","symbolLocation":96,"sourceFile":"NoteListView.swift","sourceLine":17},{"imageIndex":1,"symbol":"UIApplicationMain","symbolLocation":148}]}],"usedImages":[{"name":"NotesDemo","arch":"arm64"},{"name":"UIKitCore","arch":"arm64"}]}"#
);

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

pub fn sample_devices(backend_id: &str) -> Vec<DeviceDescriptor> {
    let device = |id: &str,
                  name: &str,
                  kind,
                  platform,
                  os: &str,
                  model: &str,
                  state,
                  reason: Option<&str>| DeviceDescriptor {
        id: id.into(),
        name: name.into(),
        kind,
        platform,
        os_version: os.into(),
        model_name: model.into(),
        model_identifier: None,
        state,
        backend_id: backend_id.into(),
        unavailability_reason: reason.map(Into::into),
    };
    vec![
        device(
            "FAKE-IPHONE",
            "Fake iPhone",
            DeviceKind::Simulator,
            DevicePlatform::Ios,
            "26.3",
            "iPhone 17",
            DeviceState::Booted,
            None,
        ),
        device(
            "FAKE-IPAD",
            "Fake iPad",
            DeviceKind::Simulator,
            DevicePlatform::IpadOs,
            "26.3",
            "iPad (A16)",
            DeviceState::Shutdown,
            None,
        ),
        device(
            "FAKE-PHONE",
            "Fake Phone",
            DeviceKind::Physical,
            DevicePlatform::Ios,
            "27.1",
            "iPhone 18 Pro",
            DeviceState::Unavailable,
            Some("Locked"),
        ),
    ]
}

pub fn sample_reports() -> Vec<DiagnosticReport> {
    let report = |id: &str, kind, process: &str, bundle: Option<&str>, date| DiagnosticReport {
        id: id.into(),
        kind,
        name: id.into(),
        process_name: process.into(),
        bundle_id: bundle.map(Into::into),
        date: at(date),
    };
    vec![
        report(
            "NotesDemo-2026-12-03-101500.ips",
            ReportKind::Crash,
            "NotesDemo",
            Some("com.example.Notes"),
            1_796_292_900,
        ),
        report(
            "NotesDemo-2026-12-02-180210.hang",
            ReportKind::Hang,
            "NotesDemo",
            Some("com.example.Notes"),
            1_796_234_530,
        ),
        report(
            "JetsamEvent-2026-12-01-090000.ips",
            ReportKind::Diagnostic,
            "JetsamEvent",
            None,
            1_796_115_600,
        ),
    ]
}

pub fn sample_logs() -> Vec<LogEntry> {
    vec![
        LogEntry {
            date: at(1_796_292_880),
            level: LogLevel::Notice,
            process: "NotesDemo".into(),
            process_id: Some(4242),
            subsystem: Some("com.example.Notes".into()),
            category: Some("sync".into()),
            message: "Sync started".into(),
        },
        LogEntry {
            date: at(1_796_292_890),
            level: LogLevel::Error,
            process: "NotesDemo".into(),
            process_id: Some(4242),
            subsystem: Some("com.example.Notes".into()),
            category: Some("sync".into()),
            message: "Sync failed: the server returned 503".into(),
        },
        LogEntry {
            date: at(1_796_292_895),
            level: LogLevel::Info,
            process: "SpringBoard".into(),
            process_id: Some(60),
            subsystem: None,
            category: None,
            message: "Application com.example.Notes did become active".into(),
        },
    ]
}

pub fn sample_apps() -> Vec<AppInfo> {
    let app = |id: &str, name: &str, system| AppInfo {
        bundle_id: id.into(),
        name: name.into(),
        version: Some(if system { "26.3" } else { "1.2" }.into()),
        is_system_app: system,
        process_id: None,
    };
    vec![
        app("com.apple.mobilesafari", "Safari", true),
        app("com.apple.Preferences", "Settings", true),
        app("com.example.Notes", "Notes Demo", false),
    ]
}

pub fn sample_tree(size: Size) -> UiElement {
    UiElement::new("Application", Rect::new(0.0, 0.0, size.width, size.height))
        .label("Notes Demo")
        .children(vec![
            UiElement::new("StaticText", Rect::new(24.0, 120.0, 200.0, 34.0))
                .label("Welcome")
                .traits(&["header"]),
            UiElement::new("TextField", Rect::new(24.0, 200.0, size.width - 48.0, 44.0))
                .label("Email")
                .value("")
                .identifier("email-field"),
            UiElement::new("Button", Rect::new(24.0, 270.0, size.width - 48.0, 50.0))
                .label("Sign In")
                .identifier("sign-in"),
            UiElement::new("Button", Rect::new(24.0, 340.0, 80.0, 44.0))
                .label("Help")
                .disabled(),
        ])
}

#[derive(Debug, Clone, PartialEq)]
pub enum FakeEvent {
    Touch(TouchPhase, Point),
    /// A touch from any finger but the first.
    ExtraTouch(TouchPoint),
    Key(HidKey, KeyPhase),
    Button(HardwareButton),
    SystemAction(SystemAction),
    Screenshot(ScreenshotRequest),
    Launch(String),
    Terminate(String),
    Install(PathBuf),
    Uninstall(String),
    OpenUrl(String),
    DownloadAppData(String),
}

struct SessionState {
    events: Vec<FakeEvent>,
    tree: UiElement,
    apps: Vec<AppInfo>,
    foreground: Option<String>,
    orientation: DeviceOrientation,
    reports: Vec<DiagnosticReport>,
    logs: Vec<LogEntry>,
    /// Every touch waits this long, so tests can catch a gesture in the middle.
    touch_delay: Duration,
}

pub struct FakeSession {
    device: DeviceDescriptor,
    display: DisplayInfo,
    state: Mutex<SessionState>,
}

impl FakeSession {
    pub fn new(device: DeviceDescriptor) -> Self {
        Self::with_display(
            device,
            DisplayInfo {
                pixel_width: 1206.0,
                pixel_height: 2622.0,
                scale: 3.0,
            },
        )
    }

    pub fn with_display(device: DeviceDescriptor, display: DisplayInfo) -> Self {
        let tree = sample_tree(display.point_size());
        Self {
            device,
            display,
            state: Mutex::new(SessionState {
                events: Vec::new(),
                tree,
                apps: sample_apps(),
                foreground: None,
                orientation: DeviceOrientation::Portrait,
                reports: sample_reports(),
                logs: sample_logs(),
                touch_delay: Duration::ZERO,
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SessionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn events(&self) -> Vec<FakeEvent> {
        self.state().events.clone()
    }

    pub fn clear_events(&self) {
        self.state().events.clear();
    }

    /// Finger-0 touches only.
    pub fn touches(&self) -> Vec<(TouchPhase, Point)> {
        self.events()
            .into_iter()
            .filter_map(|e| {
                if let FakeEvent::Touch(phase, point) = e {
                    Some((phase, point))
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn set_ui_tree(&self, tree: UiElement) {
        self.state().tree = tree;
    }

    pub fn set_orientation(&self, orientation: DeviceOrientation) {
        self.state().orientation = orientation;
    }

    pub fn set_touch_delay(&self, delay: Duration) {
        self.state().touch_delay = delay;
    }

    pub fn set_reports(&self, reports: Vec<DiagnosticReport>) {
        self.state().reports = reports;
    }

    fn record(&self, event: FakeEvent) {
        self.state().events.push(event);
    }
}

#[async_trait]
impl DeviceSession for FakeSession {
    fn device(&self) -> DeviceDescriptor {
        self.device.clone()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities(0x7FFF)
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        Some(self.display)
    }

    fn orientation(&self) -> DeviceOrientation {
        self.state().orientation
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        self.record(FakeEvent::Screenshot(request));
        let turned = request.quarter_turns % 2 == 1;
        let native_points = self.display.point_size();
        let points = if turned {
            Size::new(native_points.height, native_points.width)
        } else {
            native_points
        };
        let (width, height) = match request.resolution {
            ImageResolution::Native => (
                points.width * self.display.scale,
                points.height * self.display.scale,
            ),
            ImageResolution::Points => (points.width, points.height),
        };
        Ok(EncodedScreenshot {
            data: TINY_PNG.to_vec(),
            format: request.format,
            image_width: width.round() as u32,
            image_height: height.round() as u32,
            point_size: points,
            scale: self.display.scale,
        })
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        let delay = self.state().touch_delay;
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.record(FakeEvent::Touch(phase, at));
        Ok(())
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        for touch in touches {
            if touch.finger == 0 {
                self.send_touch(touch.phase, touch.location).await?;
            } else {
                self.record(FakeEvent::ExtraTouch(*touch));
            }
        }
        Ok(())
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        self.record(FakeEvent::Key(key, phase));
        Ok(())
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        self.record(FakeEvent::Button(button));
        Ok(())
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        self.record(FakeEvent::SystemAction(action));
        Ok(())
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        Ok(self.state().tree.clone())
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        Ok(self.state().apps.clone())
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        let state = self.state();
        Ok(state
            .apps
            .iter()
            .find(|a| Some(&a.bundle_id) == state.foreground.as_ref())
            .cloned())
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        _options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        let mut state = self.state();
        if !state.apps.iter().any(|a| a.bundle_id == bundle_id) {
            return Err(DeviceError::OperationFailed(format!(
                "{bundle_id} is not installed."
            )));
        }
        state.events.push(FakeEvent::Launch(bundle_id.into()));
        state.foreground = Some(bundle_id.into());
        Ok(Some(4242))
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::Terminate(bundle_id.into()));
        if state.foreground.as_deref() == Some(bundle_id) {
            state.foreground = None;
        }
        Ok(())
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::Install(path.to_path_buf()));
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bundle_id =
            crate::build::bundle_id_of(path).unwrap_or_else(|| format!("com.example.{name}"));
        state.apps.retain(|a| a.bundle_id != bundle_id);
        state.apps.push(AppInfo {
            bundle_id,
            name,
            version: Some("1.0".into()),
            is_system_app: false,
            process_id: None,
        });
        Ok(())
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        let mut state = self.state();
        state.events.push(FakeEvent::Uninstall(bundle_id.into()));
        state.apps.retain(|a| a.bundle_id != bundle_id);
        Ok(())
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        self.record(FakeEvent::OpenUrl(url.into()));
        Ok(())
    }

    async fn download_app_data(&self, bundle_id: &str, directory: &Path) -> DeviceResult<PathBuf> {
        let name = {
            let mut state = self.state();
            let Some(app) = state
                .apps
                .iter()
                .find(|a| a.bundle_id == bundle_id)
                .cloned()
            else {
                return Err(DeviceError::OperationFailed(format!(
                    "{bundle_id} is not installed."
                )));
            };
            state
                .events
                .push(FakeEvent::DownloadAppData(bundle_id.into()));
            app.name
        };
        let package = directory.join(format!("{name}.xcappdata"));
        let documents = package.join("AppData/Documents");
        std::fs::create_dir_all(&documents)
            .map_err(|e| DeviceError::OperationFailed(e.to_string()))?;
        std::fs::write(
            documents.join("notes.txt"),
            format!("Fake data for {bundle_id}\n"),
        )
        .map_err(|e| DeviceError::OperationFailed(e.to_string()))?;
        Ok(package)
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        let mut reports = self.state().reports.clone();
        reports.sort_by_key(|r| std::cmp::Reverse(r.date));
        Ok(reports)
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        if !self.state().reports.iter().any(|r| r.id == id) {
            return Err(DeviceError::OperationFailed(format!(
                "There is no report named {id}."
            )));
        }
        Ok(SAMPLE_CRASH_REPORT.as_bytes().to_vec())
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        _interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        // The fake ignores `interval`: its sample lines have fixed dates.
        let matching: Vec<LogEntry> = self
            .state()
            .logs
            .iter()
            .filter(|e| filter.matches(e))
            .cloned()
            .collect();
        let skip = matching.len().saturating_sub(limit as usize);
        Ok(matching.into_iter().skip(skip).collect())
    }
}

pub struct FakeBackend {
    id: String,
    devices: Mutex<Vec<DeviceDescriptor>>,
    sessions: Mutex<HashMap<String, Arc<FakeSession>>>,
}

impl FakeBackend {
    pub fn new() -> Self {
        Self::with_devices("fake", sample_devices("fake"))
    }

    pub fn with_devices(id: &str, devices: Vec<DeviceDescriptor>) -> Self {
        Self {
            id: id.into(),
            devices: Mutex::new(devices),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The session handed out for `id`, opening it if needed.
    pub fn fake_session(&self, id: &str) -> Option<Arc<FakeSession>> {
        let device = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()?;
        let mut sessions = self.sessions.lock().unwrap();
        Some(
            sessions
                .entry(id.into())
                .or_insert_with(|| Arc::new(Self::make_session(device)))
                .clone(),
        )
    }

    pub fn set_devices(&self, devices: Vec<DeviceDescriptor>) {
        *self.devices.lock().unwrap() = devices;
    }

    fn make_session(device: DeviceDescriptor) -> FakeSession {
        if device.platform == DevicePlatform::IpadOs {
            FakeSession::with_display(
                device,
                DisplayInfo {
                    pixel_width: 1640.0,
                    pixel_height: 2360.0,
                    scale: 2.0,
                },
            )
        } else {
            FakeSession::new(device)
        }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut DeviceDescriptor)) -> DeviceResult<()> {
        let mut devices = self.devices.lock().unwrap();
        let device = devices
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        change(device);
        Ok(())
    }
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl DeviceBackend for FakeBackend {
    async fn devices(&self, _refresh: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(self.devices.lock().unwrap().clone())
    }

    async fn boot(&self, id: &str) -> DeviceResult<()> {
        self.update(id, |d| {
            d.state = DeviceState::Booted;
            d.unavailability_reason = None;
        })
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        self.update(id, |d| {
            d.state = DeviceState::Shutdown;
            d.unavailability_reason = None;
        })?;
        self.sessions.lock().unwrap().remove(id);
        Ok(())
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        let device = self
            .devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| DeviceError::DeviceNotFound(id.into()))?;
        if !device.is_booted() {
            return Err(DeviceError::NotBooted(device.name));
        }
        let session = self.fake_session(id).expect("device exists");
        Ok(session)
    }
}
