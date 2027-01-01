//! One running phone as a [`DeviceSession`].
//!
//! x86sim's JSON and comma-separated gestures use upright screen points. Never
//! send separate numeric arguments (those would be unrotated framebuffer pixels).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use image::{DynamicImage, RgbImage};
use serde::Deserialize;
use tether_android_host::session::{encode_picture, encode_screenshot};
use tether_core::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use tether_core::app_files::{AppContainer, AppFileEntry};
use tether_core::device::{DeviceSession, edge_swipe};
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::{
    AppInfo, AppLaunchOptions, Capabilities, DeviceDescriptor, DeviceError, DeviceResult,
    DeviceUtility, DiagnosticReport, DisplayInfo, EncodedScreenshot, HardwareButton, HidKey,
    ImageFormat, ImageResolution, KeyModifiers, KeyPhase, Keystroke, LogEntry, LogFilter, Point,
    Rect, ScreenshotRequest, Size, SystemAction, TouchPhase, TouchPoint, UiElement,
};
use tether_core::orientation::DeviceOrientation;
use tether_core::settings::{DeviceSetting, DeviceSettingsState, GeoLocation};
use tether_core::user_defaults::DomainContents;
use tokio::sync::{Mutex, MutexGuard};

use crate::control::Control;
use crate::failure;
use crate::launcher::path_text;
use crate::live::Live;
use crate::ring::Frame;

/// The dash of a US keyboard, by its HID usage.
const MINUS: HidKey = HidKey(0x2d);
const KEY_C: HidKey = HidKey(0x06);
const KEY_V: HidKey = HidKey(0x19);
const KEY_X: HidKey = HidKey(0x1b);

/// How long a tap and a press of a button take.
const PRESS: Duration = Duration::from_millis(60);

const WRONG: &str = "Cannot verify the identity of this simulator.";

/// What a session needs to know about its phone. Whoever implements it answers for the phone's
/// identity: commands go to no other phone.
#[async_trait]
pub trait Phone: Send + Sync {
    /// The name the launcher lists it under, which its answers have to carry.
    fn name(&self) -> &str;
    fn descriptor(&self) -> DeviceDescriptor;
    /// Whether the phone is still the one this session was opened for, and may be used.
    fn available(&self) -> bool;
    /// A private folder for screenshots on their way.
    fn scratch(&self) -> &Path;
    fn state(&self) -> &SessionState;
    /// What a session can do with this phone.
    fn capabilities(&self) -> Capabilities {
        crate::capabilities()
    }
    /// The phone's screen and input, when this process may use them directly. Without them every
    /// picture and every touch is a launcher command.
    fn live(&self) -> Option<&Live> {
        None
    }
    /// The phone's settings, files and logs, when they are this session's to change.
    fn control(&self) -> Option<&Control> {
        None
    }
    /// Runs one launcher command on this phone.
    async fn phone(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>>;
}

/// What a session remembers of its phone: one command runs at a time, on a screen measured once.
#[derive(Default)]
pub struct SessionState {
    gate: Mutex<()>,
    display: OnceLock<DisplayInfo>,
}

impl SessionState {
    /// Waits for the command that runs now, and keeps the next one from starting.
    pub async fn hold(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().await
    }
}

pub struct Session<P: ?Sized>(pub Arc<P>);

#[derive(Deserialize)]
struct Snapshot {
    schema: u32,
    phone: String,
    platform: Option<String>,
    #[serde(default)]
    rot: u16,
    screen: [f64; 2],
    front: Vec<String>,
    elements: Vec<Element>,
}

#[derive(Deserialize)]
struct Element {
    role: String,
    #[serde(default)]
    rot: u16,
    label: Option<String>,
    value: Option<String>,
    id: Option<String>,
    hint: Option<String>,
    enabled: Option<bool>,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    covered: bool,
    #[serde(default)]
    focused: bool,
    frame: [f64; 4],
}

impl Snapshot {
    /// The display's size in points, upright for a phone held upright.
    fn native(&self) -> DeviceResult<Size> {
        let [width, height] = self.screen;
        Ok(held(self.rot)?.upright_size(Size::new(width, height)))
    }
}

/// How the phone is held for an interface that stands upright after this turn.
fn held(turn: u16) -> DeviceResult<DeviceOrientation> {
    match turn {
        0 => Ok(DeviceOrientation::Portrait),
        90 => Ok(DeviceOrientation::LandscapeLeft),
        180 => Ok(DeviceOrientation::PortraitUpsideDown),
        270 => Ok(DeviceOrientation::LandscapeRight),
        _ => Err(failure("Invalid simulator geometry.")),
    }
}

impl Element {
    /// The element with its place on a display of `native` points.
    fn into_ui(self, native: Size) -> DeviceResult<UiElement> {
        let [x, y, w, h] = self.frame;
        let held = held(self.rot)?;
        let corner = |x, y| held.native_point(Point::new(x, y), native);
        let (a, b) = (corner(x, y), corner(x + w, y + h));
        let mut traits = vec![];
        if self.selected {
            traits.push("selected".into());
        }
        if self.focused {
            traits.push("focused".into());
        }
        let role = match self.role.as_str() {
            "button" => "Button",
            "switch" => "Switch",
            "textfield" => "TextField",
            "securetextfield" => "SecureTextField",
            "statictext" | "text" => "StaticText",
            "searchfield" => "SearchField",
            "link" => "Link",
            "image" => "Image",
            other => other,
        };
        Ok(UiElement {
            role: role.into(),
            label: self.label,
            value: self.value,
            identifier: self.id,
            hint: self.hint,
            frame: Rect::new(
                a.x.min(b.x),
                a.y.min(b.y),
                (a.x - b.x).abs(),
                (a.y - b.y).abs(),
            ),
            is_enabled: self.enabled.unwrap_or(true) && !self.covered,
            traits,
            children: vec![],
        })
    }
}

#[derive(Deserialize)]
struct Apps {
    schema: u32,
    phone: String,
    apps: BTreeMap<String, serde_json::Value>,
}

fn bundle(id: &str) -> DeviceResult<&str> {
    if id.is_empty()
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return Err(failure("Invalid app identifier."));
    }
    Ok(id)
}

impl<P: Phone + ?Sized + 'static> Session<P> {
    async fn access(&self) -> DeviceResult<MutexGuard<'_, ()>> {
        let guard = self.0.state().hold().await;
        if !self.0.available() {
            return Err(DeviceError::Cancelled);
        }
        Ok(guard)
    }

    async fn snapshot(&self) -> DeviceResult<Snapshot> {
        let bytes = self.0.phone(&["snapshot", "--json"], 20).await?;
        let snap: Snapshot =
            serde_json::from_slice(&bytes).map_err(|_| failure("Invalid simulator snapshot."))?;
        if snap.schema != 1
            || snap.phone != self.0.name()
            || snap.platform.as_deref().is_some_and(|p| p != "ios")
        {
            return Err(failure(WRONG));
        }
        if snap.rot != 0 && self.0.live().is_none() {
            return Err(DeviceError::Unsupported(
                "a rotated simulator screen".into(),
            ));
        }
        if !snap.screen.iter().all(|v| (1.0..=8192.0).contains(v)) {
            return Err(failure("Invalid simulator geometry."));
        }
        if let Some(info) = self.0.state().display.get()
            && snap.native()? != info.point_size()
        {
            return Err(DeviceError::Unsupported(
                "a change of simulator screen size or orientation".into(),
            ));
        }
        Ok(snap)
    }

    async fn frame(&self) -> DeviceResult<(Vec<u8>, DisplayInfo)> {
        let Size { width, height } = self.snapshot().await?.native()?;
        let dir = tempfile::tempdir_in(self.0.scratch())
            .map_err(|_| failure("Cannot create a private screenshot folder."))?;
        let file = dir.path().join("screen.png");
        self.0.phone(&["screenshot", path_text(&file)?], 20).await?;
        let invalid = || failure("Invalid simulator screenshot.");
        let meta = file.symlink_metadata().map_err(|_| invalid())?;
        if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
            return Err(invalid());
        }
        let png = std::fs::read(file).map_err(|_| invalid())?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.get(12..16) != Some(b"IHDR") {
            return Err(invalid());
        }
        let dimension = |start| -> DeviceResult<f64> {
            let bytes = png.get(start..start + 4).ok_or_else(invalid)?;
            Ok(f64::from(u32::from_be_bytes(
                bytes.try_into().map_err(|_| invalid())?,
            )))
        };
        let info = geometry(dimension(16)?, dimension(20)?, Size::new(width, height))?;
        Ok((png, info))
    }

    async fn capture(
        &self,
        request: ScreenshotRequest,
    ) -> DeviceResult<(EncodedScreenshot, DisplayInfo)> {
        let encoded = if let Some(ring) = self.0.live().and_then(Live::ring) {
            let frame = tokio::time::timeout(Duration::from_secs(5), ring.next(0))
                .await
                .map_err(|_| DeviceError::TimedOut("the simulator's picture".into()))??;
            let points = match self.display_info() {
                Some(info) => info.point_size(),
                None => self.snapshot().await?.native()?,
            };
            let info = geometry(f64::from(frame.width), f64::from(frame.height), points)?;
            tokio::task::spawn_blocking(move || {
                Ok((encode_picture(picture(&frame), &request, info.scale)?, info))
            })
        } else {
            let (png, info) = self.frame().await?;
            tokio::task::spawn_blocking(move || {
                Ok((encode_screenshot(&png, 0, &request, info.scale)?, info))
            })
        };
        encoded
            .await
            .map_err(|_| failure("Could not encode simulator screenshot."))?
    }

    /// Measures the screen, once, and proves that a first picture decodes before anyone relies on
    /// this phone.
    pub async fn measure(&self) -> DeviceResult<()> {
        let check =
            ScreenshotRequest::new(ImageFormat::Png, ImageResolution::Points).limited(Some(8));
        let (_, info) = self.capture(check).await?;
        self.0
            .state()
            .display
            .set(info)
            .map_err(|_| failure("Simulator already measured."))
    }

    fn point(&self, p: Point) -> DeviceResult<String> {
        let size = self
            .display_info()
            .ok_or_else(|| failure(WRONG))?
            .point_size();
        if !(0.0..size.width).contains(&p.x) || !(0.0..size.height).contains(&p.y) {
            return Err(failure("Point outside the simulator screen."));
        }
        Ok(format!("{},{}", p.x, p.y))
    }

    /// The phone's input, if this process may use it directly.
    fn live(&self) -> DeviceResult<Option<&Live>> {
        if self.0.available() {
            Ok(self.0.live())
        } else {
            Err(DeviceError::Cancelled)
        }
    }

    /// The same for what only works that way.
    fn direct(&self, what: &str) -> DeviceResult<&Live> {
        self.live()?
            .ok_or_else(|| DeviceError::Unsupported(what.into()))
    }

    fn control(&self, what: &str) -> DeviceResult<&Control> {
        if !self.0.available() {
            return Err(DeviceError::Cancelled);
        }
        self.0
            .control()
            .ok_or_else(|| DeviceError::Unsupported(what.into()))
    }

    async fn key(&self, stroke: Keystroke) -> DeviceResult<()> {
        let held = [
            (KeyModifiers::CONTROL, "ctrl+"),
            (KeyModifiers::OPTION, "alt+"),
            (KeyModifiers::SHIFT, "shift+"),
            (KeyModifiers::COMMAND, "cmd+"),
        ];
        let mut combination: String = held
            .iter()
            .filter(|(modifier, _)| stroke.modifiers.contains(*modifier))
            .map(|(_, name)| *name)
            .collect();
        combination.push_str(&format!("{:#04x}", stroke.key.0));
        self.0
            .phone(&["key", &combination, "--after", "none"], 15)
            .await
            .map(drop)
    }

    async fn apps(&self) -> DeviceResult<Vec<AppInfo>> {
        let bytes = self.0.phone(&["listapps", "--json"], 30).await?;
        let list: Apps =
            serde_json::from_slice(&bytes).map_err(|_| failure("Invalid simulator app list."))?;
        if list.schema != 1 || list.phone != self.0.name() {
            return Err(failure(WRONG));
        }
        Ok(list
            .apps
            .into_iter()
            .map(|(id, item)| {
                let user = item["ApplicationType"] == "User";
                AppInfo {
                    name: item["CFBundleDisplayName"]
                        .as_str()
                        .or(item["CFBundleName"].as_str())
                        .unwrap_or(&id)
                        .into(),
                    bundle_id: id,
                    version: item["CFBundleShortVersionString"]
                        .as_str()
                        .map(str::to_owned),
                    is_system_app: item["ApplicationType"] == "System",
                    is_developer_app: user,
                    is_removable: user,
                    process_id: None,
                }
            })
            .collect())
    }
}

/// The display a picture of this size shows, which is `points` large.
fn geometry(pixel_width: f64, pixel_height: f64, points: Size) -> DeviceResult<DisplayInfo> {
    let scale = pixel_width / points.width;
    if !(1.0..=4.0).contains(&scale)
        || pixel_width * pixel_height > 20_000_000.0
        || pixel_height / points.height != scale
    {
        return Err(failure("Invalid simulator screenshot."));
    }
    Ok(DisplayInfo {
        pixel_width,
        pixel_height,
        scale,
    })
}

fn picture(frame: &Frame) -> DynamicImage {
    let row = frame.width as usize * 4;
    let pixels = frame
        .rows
        .chunks_exact(frame.stride as usize)
        .flat_map(|stride| stride[..row].as_chunks::<4>().0)
        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
        .collect();
    RgbImage::from_raw(frame.width, frame.height, pixels)
        .unwrap_or_default()
        .into()
}

#[async_trait]
impl<P: Phone + ?Sized + 'static> DeviceSession for Session<P> {
    fn device(&self) -> DeviceDescriptor {
        self.0.descriptor()
    }

    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    fn orientation(&self) -> DeviceOrientation {
        self.0.live().map(Live::orientation).unwrap_or_default()
    }

    async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        self.direct("rotation")?.rotate_to(orientation).await
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        self.0.state().display.get().copied()
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        let _guard = self.access().await?;
        Ok(self.capture(request).await?.0)
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        let _guard = self.access().await?;
        let snap = self.snapshot().await?;
        let size = snap.native()?;
        let turned = self.0.live().is_some();
        let screen = Rect::new(0., 0., size.width, size.height);
        let elements = snap
            .elements
            .into_iter()
            .filter(|element| !element.covered && (turned || element.rot == 0))
            .map(|element| element.into_ui(size));
        Ok(UiElement::new("Application", screen).children(elements.collect::<Result<_, _>>()?))
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        self.send_touches(&[TouchPoint::new(0, phase, at)]).await
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        let size = self
            .display_info()
            .ok_or_else(|| failure(WRONG))?
            .point_size();
        self.direct("touch input")?
            .input()
            .touches(touches, size)
            .await
    }

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        if self.live()?.is_some() {
            self.point(at)?;
            return self.long_press(at, PRESS).await;
        }
        let _guard = self.access().await?;
        let point = self.point(at)?;
        self.snapshot().await?;
        self.0
            .phone(&["tap", &point, "--after", "none"], 15)
            .await
            .map(drop)
    }

    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        if self.live()?.is_some() {
            return self.stroke(&[from, to], duration).await;
        }
        let _guard = self.access().await?;
        let (a, b) = (self.point(from)?, self.point(to)?);
        self.snapshot().await?;
        self.0
            .phone(
                &[
                    "swipe",
                    &a,
                    &b,
                    &duration.as_millis().to_string(),
                    "--after",
                    "none",
                ],
                30,
            )
            .await
            .map(drop)
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        self.direct("keyboard input")?.input().key(key, phase).await
    }

    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        if let Some(live) = self.live()? {
            return live.press(keystroke).await;
        }
        let _guard = self.access().await?;
        self.key(keystroke).await
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        if action == SystemAction::Shake {
            return self.direct("shake")?.input().send("shake").await;
        }
        let size = self.display_info().map(|info| info.point_size());
        let Some((from, to)) = size.and_then(|size| edge_swipe(action, size)) else {
            return Err(DeviceError::Unsupported(action.raw_name().into()));
        };
        self.swipe(from, to, Duration::from_millis(300)).await
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        let live = self.direct(&format!("holding the {} button", button.raw_name()))?;
        live.hold(button, duration).await
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        if let Some(live) = self.live()? {
            return live.hold(button, PRESS).await;
        }
        let _guard = self.access().await?;
        let args: &[&str] = match button {
            HardwareButton::Home => &["home"],
            HardwareButton::Lock => &["lock"],
            HardwareButton::AppSwitcher => &["appswitcher"],
            HardwareButton::VolumeUp => &["button", "volup"],
            HardwareButton::VolumeDown => &["button", "voldown"],
            HardwareButton::Siri => &["button", "siri"],
            HardwareButton::Side | HardwareButton::Action => {
                return Err(DeviceError::Unsupported(format!(
                    "the {} button",
                    button.raw_name()
                )));
            }
        };
        self.0.phone(args, 15).await.map(drop)
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        let _guard = self.access().await?;
        if text.contains('\0') {
            return Err(DeviceError::Unsupported("typing NUL".into()));
        }
        // The launcher interprets flags anywhere in argv, so a dash in front is typed as a key.
        let rest = text.trim_start_matches('-');
        for _ in 0..text.len() - rest.len() {
            self.key(Keystroke::plain(MINUS)).await?;
        }
        if rest.is_empty() {
            return Ok(());
        }
        self.0
            .phone(&["type", rest, "--after", "none"], 30)
            .await
            .map(drop)
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        let _guard = self.access().await?;
        self.apps().await
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        let _guard = self.access().await?;
        let front = self.snapshot().await?.front;
        Ok(self
            .apps()
            .await?
            .into_iter()
            .find(|app| Some(&app.bundle_id) == front.first()))
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        let _guard = self.access().await?;
        // Fleet places the simulator .app under Payload/ and stages it as build-N.ipa.
        // The agent rejects builds for physical devices before calling install_app.
        let staged = path.is_file() && path.extension().is_some_and(|ext| ext == "ipa");
        let bundle = path.is_dir() && path.extension().is_some_and(|ext| ext == "app");
        if !path.is_absolute() || !(staged || bundle) {
            return Err(DeviceError::Unsupported(
                "installing this simulator build".into(),
            ));
        }
        self.0
            .phone(&["install", path_text(path)?], 120)
            .await
            .map(drop)
    }

    async fn launch_app(&self, id: &str, options: &AppLaunchOptions) -> DeviceResult<Option<i32>> {
        if let Ok(control) = self.control("launching apps")
            && options.android_extras.is_empty()
        {
            return control.launch(bundle(id)?, options).await;
        }
        let _guard = self.access().await?;
        if !options.environment.is_empty()
            || !options.arguments.is_empty()
            || !options.android_extras.is_empty()
        {
            return Err(DeviceError::Unsupported(
                "custom launch arguments or environment".into(),
            ));
        }
        let mut args = vec!["launch"];
        if options.terminate_running {
            args.push("--terminate-running-process");
        }
        args.push(bundle(id)?);
        self.0.phone(&args, 30).await?;
        Ok(None)
    }

    async fn terminate_app(&self, id: &str) -> DeviceResult<()> {
        let _guard = self.access().await?;
        self.0
            .phone(&["terminate", bundle(id)?], 30)
            .await
            .map(drop)
    }

    async fn uninstall_app(&self, id: &str) -> DeviceResult<()> {
        let _guard = self.access().await?;
        self.0
            .phone(&["uninstall", bundle(id)?], 60)
            .await
            .map(drop)
    }

    // MARK: Beyond the screen

    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        self.control("telling which apps run")?.running_apps().await
    }

    async fn toggle_keyboard(&self) -> DeviceResult<()> {
        let control = self.control("showing and hiding the keyboard")?;
        control.run(&["keyboard", "software", "toggle"], 30).await
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        let control = self.control("opening URLs")?;
        if url.is_empty() || url.starts_with('-') {
            return Err(failure("This is not a URL."));
        }
        control.run(&["openurl", url], 60).await
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        self.control("reading settings")?.settings().await
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        self.control("changing settings")?.apply(setting).await
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        let control = self.control("simulating a location")?;
        control.go_to(location).await
    }

    async fn play_route(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        let control = self.control("simulating a location")?;
        control.follow(route, speed).await
    }

    async fn send_push_notification(&self, payload: &[u8], app: &str) -> DeviceResult<()> {
        let control = self.control("sending push notifications")?;
        control.push(payload, bundle(app)?).await
    }

    async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        app: Option<&str>,
    ) -> DeviceResult<()> {
        let control = self.control("changing permissions")?;
        let app = app.map(bundle).transpose()?;
        control.change_permission(change, service, app).await
    }

    async fn list_app_permissions(&self, app: Option<&str>) -> DeviceResult<serde_json::Value> {
        self.control("listing permissions")?.permissions(app)
    }

    async fn set_status_bar_override(&self, bar: Option<&StatusBarOverride>) -> DeviceResult<()> {
        let control = self.control("overriding the status bar")?;
        control.status_bar(bar).await
    }

    async fn reset_keychain(&self) -> DeviceResult<()> {
        let control = self.control("resetting the keychain")?;
        control.run(&["keychain", "reset"], 60).await
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        let control = self.control("simulating a memory warning")?;
        control.run(&["memwarn"], 30).await
    }

    async fn set_ca_debug(&self, option: &str, enabled: bool) -> DeviceResult<()> {
        let control = self.control("setting a Core Animation debug option")?;
        if option != "debug_slow_animations" {
            return Err(DeviceError::Unsupported(
                "the color overlays of Core Animation on Linux".into(),
            ));
        }
        control.slow_animations(enabled).await
    }

    async fn device_utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        self.control("device controls")?.utility(request).await
    }

    async fn add_media(&self, paths: &[String]) -> DeviceResult<()> {
        self.control("importing media")?.add_media(paths).await
    }

    fn clipboard_unavailable(&self) -> Option<String> {
        let reached = self.0.control().is_some();
        (!reached).then(|| "Tether cannot reach this device's clipboard.".into())
    }

    async fn clipboard_text(&self) -> DeviceResult<String> {
        self.control("reading the clipboard")?.clipboard().await
    }

    async fn pasteboard_text(&self) -> DeviceResult<Option<String>> {
        let text = self.control("reading the pasteboard")?.clipboard().await?;
        Ok(Some(text).filter(|text| !text.is_empty()))
    }

    async fn set_clipboard_text(&self, text: &str) -> DeviceResult<()> {
        let control = self.control("writing the clipboard")?;
        control.set_clipboard(text).await
    }

    async fn paste_text(&self, text: &str, insert: bool) -> DeviceResult<()> {
        self.control("pasting text")?.set_clipboard(text).await?;
        if insert {
            self.press(Keystroke::new(KEY_V, KeyModifiers::COMMAND))
                .await?;
        }
        Ok(())
    }

    async fn copy_selection(&self, cut: bool) -> DeviceResult<Option<String>> {
        let control = self.control("copying")?;
        let key = if cut { KEY_X } else { KEY_C };
        let copy = self.press(Keystroke::new(key, KeyModifiers::COMMAND));
        control.copied(copy).await
    }

    async fn clear_app_data(&self, app: &str) -> DeviceResult<()> {
        let control = self.control("clearing app data")?;
        control.clear_app(bundle(app)?).await
    }

    async fn download_app_data(&self, app: &str, folder: &Path) -> DeviceResult<PathBuf> {
        let control = self.control("downloading app data")?;
        control.download(bundle(app)?, folder).await
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        Ok(self.control("crash reports")?.reports())
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        self.control("crash reports")?.report(id)
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        let control = self.control("device logs")?;
        control.logs(filter, interval, limit).await
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        self.control("reading the language")?.locale().await
    }

    async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        let control = self.control("changing the language")?;
        control.set_locale(locale).await
    }

    async fn user_defaults(
        &self,
        app: &str,
        domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        let control = self.control("reading an app's preferences")?;
        control.defaults(bundle(app)?, domain).await
    }

    async fn set_user_default(
        &self,
        app: &str,
        domain: Option<&str>,
        key: &str,
        value: &serde_json::Value,
    ) -> DeviceResult<()> {
        let control = self.control("changing an app's preferences")?;
        control.set_default(bundle(app)?, domain, key, value).await
    }

    async fn remove_user_default(
        &self,
        app: &str,
        domain: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        let control = self.control("changing an app's preferences")?;
        control.remove_default(bundle(app)?, domain, key).await
    }

    async fn list_app_files(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        let control = self.control("listing an app's files")?;
        control.files(bundle(app)?, container, path).await
    }

    async fn app_file_info(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        let control = self.control("reading an app's files")?;
        control.file(bundle(app)?, container, path).await
    }

    async fn pull_app_file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        to: &Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        let control = self.control("reading an app's files")?;
        control.pull(bundle(app)?, container, path, to, limit).await
    }

    async fn push_app_file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        from: &Path,
    ) -> DeviceResult<()> {
        let control = self.control("writing an app's files")?;
        control.push_file(bundle(app)?, container, path, from).await
    }
}
