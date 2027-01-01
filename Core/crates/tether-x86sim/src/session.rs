//! One running phone as a [`DeviceSession`].
//!
//! x86sim's JSON and comma-separated gestures use upright screen points. Never
//! send separate numeric arguments (those would be unrotated framebuffer pixels).
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tether_android_host::session::encode_screenshot;
use tether_core::device::DeviceSession;
use tether_core::model::{
    AppInfo, AppLaunchOptions, Capabilities, DeviceDescriptor, DeviceError, DeviceResult,
    DisplayInfo, EncodedScreenshot, HardwareButton, HidKey, ImageFormat, ImageResolution,
    KeyModifiers, Keystroke, Point, Rect, ScreenshotRequest, UiElement,
};
use tokio::sync::{Mutex, MutexGuard};

use crate::launcher::path_text;
use crate::{capabilities, failure};

/// The dash of a US keyboard, by its HID usage.
const MINUS: HidKey = HidKey(0x2d);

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

impl Element {
    fn into_ui(self) -> UiElement {
        let [x, y, w, h] = self.frame;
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
        UiElement {
            role: role.into(),
            label: self.label,
            value: self.value,
            identifier: self.id,
            hint: self.hint,
            frame: Rect::new(x, y, w, h),
            is_enabled: self.enabled.unwrap_or(true) && !self.covered,
            traits,
            children: vec![],
        }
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
        if snap.rot != 0 {
            return Err(DeviceError::Unsupported(
                "a rotated simulator screen".into(),
            ));
        }
        if !snap.screen.iter().all(|v| (1.0..=8192.0).contains(v)) {
            return Err(failure("Invalid simulator geometry."));
        }
        if let Some(info) = self.0.state().display.get() {
            let size = info.point_size();
            if snap.screen != [size.width, size.height] {
                return Err(DeviceError::Unsupported(
                    "a change of simulator screen size or orientation".into(),
                ));
            }
        }
        Ok(snap)
    }

    async fn frame(&self) -> DeviceResult<(Vec<u8>, DisplayInfo)> {
        let [width, height] = self.snapshot().await?.screen;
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
        let pixel_width = dimension(16)?;
        let pixel_height = dimension(20)?;
        let scale = pixel_width / width;
        if !(1.0..=4.0).contains(&scale)
            || pixel_width * pixel_height > 20_000_000.0
            || pixel_height / height != scale
        {
            return Err(invalid());
        }
        Ok((
            png,
            DisplayInfo {
                pixel_width,
                pixel_height,
                scale,
            },
        ))
    }

    async fn capture(
        &self,
        request: ScreenshotRequest,
    ) -> DeviceResult<(EncodedScreenshot, DisplayInfo)> {
        let (png, info) = self.frame().await?;
        let image =
            tokio::task::spawn_blocking(move || encode_screenshot(&png, 0, &request, info.scale))
                .await
                .map_err(|_| failure("Could not encode simulator screenshot."))??;
        Ok((image, info))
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

#[async_trait]
impl<P: Phone + ?Sized + 'static> DeviceSession for Session<P> {
    fn device(&self) -> DeviceDescriptor {
        self.0.descriptor()
    }

    fn capabilities(&self) -> Capabilities {
        capabilities()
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
        let [w, h] = snap.screen;
        Ok(
            UiElement::new("Application", Rect::new(0., 0., w, h)).children(
                snap.elements
                    .into_iter()
                    .filter(|e| !e.covered && e.rot == 0)
                    .map(Element::into_ui)
                    .collect(),
            ),
        )
    }

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        let _guard = self.access().await?;
        let point = self.point(at)?;
        self.snapshot().await?;
        self.0
            .phone(&["tap", &point, "--after", "none"], 15)
            .await
            .map(drop)
    }

    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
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

    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        let _guard = self.access().await?;
        self.key(keystroke).await
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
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
}
