//! A session seen the way the person holding the device sees it.
//!
//! Sessions work in the display's native (portrait) space. Agents should not have to know how
//! the device is turned, so the tool layer wraps a turned session in [`UprightSession`]:
//! screenshots come back upright, UI frames are in the upright picture's coordinates, and every
//! point an agent sends is mapped back to native before it reaches the device. The mapping
//! itself is [`DeviceOrientation`]'s, so it lives in one place.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::app_actions::{PermissionChange, PrivacyService, StatusBarOverride};
use crate::app_files::{AppContainer, AppFileEntry};
use crate::camera::{CameraFeedReport, CameraSource};
use crate::device::{DeviceSession, ReplacementTarget, TapDecision, TypingRoute};
use crate::locale::{DeviceLocale, LocaleChange};
use crate::model::*;
use crate::orientation::DeviceOrientation;
use crate::settings::*;
use crate::user_defaults::DomainContents;

pub struct UprightSession {
    inner: Arc<dyn DeviceSession>,
    orientation: DeviceOrientation,
    /// The display in native points.
    native: Size,
}

impl UprightSession {
    /// `session` itself when it is held upright, otherwise a wrapper that maps coordinates.
    /// The display size comes from the display info, or the UI tree for a device without one.
    pub async fn wrap(session: Arc<dyn DeviceSession>) -> Arc<dyn DeviceSession> {
        let orientation = session.orientation();
        if orientation == DeviceOrientation::Portrait {
            return session;
        }
        let native = match session.display_info() {
            Some(info) => info.point_size(),
            None => match session.ui_tree().await {
                Ok(tree) => tree.frame.size(),
                // Without a size there is nothing to map against; native is the best we have.
                Err(_) => return session,
            },
        };
        Arc::new(Self {
            inner: session,
            orientation,
            native,
        })
    }

    fn native_point(&self, upright: Point) -> Point {
        self.orientation.native_point(upright, self.native)
    }

    fn upright_tree(&self, element: UiElement) -> UiElement {
        let frame = self.orientation.upright_rect(element.frame, self.native);
        let children = element
            .children
            .into_iter()
            .map(|child| self.upright_tree(child))
            .collect();
        UiElement {
            frame,
            children,
            ..element
        }
    }
}

#[async_trait]
impl DeviceSession for UprightSession {
    fn device(&self) -> DeviceDescriptor {
        self.inner.device()
    }

    fn emulator_generation(&self) -> Option<String> {
        self.inner.emulator_generation()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }

    fn display_info(&self) -> Option<DisplayInfo> {
        self.inner.display_info().map(|info| {
            if self.orientation.is_landscape() {
                DisplayInfo {
                    pixel_width: info.pixel_height,
                    pixel_height: info.pixel_width,
                    scale: info.scale,
                }
            } else {
                info
            }
        })
    }

    fn display_change_token(&self) -> Option<u64> {
        self.inner.display_change_token()
    }

    fn display_still_for(&self) -> Option<Duration> {
        self.inner.display_still_for()
    }

    fn ui_tree_age(&self) -> Option<Duration> {
        self.inner.ui_tree_age()
    }

    fn ui_tree_process_id(&self) -> Option<i32> {
        self.inner.ui_tree_process_id()
    }

    /// Already upright.
    fn orientation(&self) -> DeviceOrientation {
        DeviceOrientation::Portrait
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        let turns = (request.quarter_turns + self.orientation.quarter_turns_to_upright()) % 4;
        self.inner
            .screenshot(ScreenshotRequest {
                quarter_turns: turns,
                ..request
            })
            .await
    }

    fn person_input_count(&self) -> u64 {
        self.inner.person_input_count()
    }

    fn prepare_for_input(&self) {
        self.inner.prepare_for_input();
    }

    async fn send_touch(&self, phase: TouchPhase, at: Point) -> DeviceResult<()> {
        self.inner.send_touch(phase, self.native_point(at)).await
    }

    async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
        let mapped: Vec<TouchPoint> = touches
            .iter()
            .map(|t| TouchPoint {
                location: self.native_point(t.location),
                ..*t
            })
            .collect();
        self.inner.send_touches(&mapped).await
    }

    async fn tap(&self, at: Point) -> DeviceResult<()> {
        self.inner.tap(self.native_point(at)).await
    }

    async fn long_press(&self, at: Point, duration: Duration) -> DeviceResult<()> {
        self.inner.long_press(self.native_point(at), duration).await
    }

    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        self.inner
            .swipe(self.native_point(from), self.native_point(to), duration)
            .await
    }

    async fn stroke(&self, path: &[Point], duration: Duration) -> DeviceResult<()> {
        let mapped: Vec<Point> = path.iter().map(|p| self.native_point(*p)).collect();
        self.inner.stroke(&mapped, duration).await
    }

    async fn double_tap(&self, at: Point) -> DeviceResult<()> {
        self.inner.double_tap(self.native_point(at)).await
    }

    async fn pinch(&self, center: Point, scale: f64, duration: Duration) -> DeviceResult<()> {
        self.inner
            .pinch(self.native_point(center), scale, duration)
            .await
    }

    async fn drag(&self, path: &[Point], hold: Duration, duration: Duration) -> DeviceResult<()> {
        let mapped: Vec<Point> = path.iter().map(|p| self.native_point(*p)).collect();
        self.inner.drag(&mapped, hold, duration).await
    }

    async fn send_key(&self, key: HidKey, phase: KeyPhase) -> DeviceResult<()> {
        self.inner.send_key(key, phase).await
    }

    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        self.inner.press(keystroke).await
    }

    async fn check_auto_replacement(&self, text: &str) -> DeviceResult<()> {
        self.inner.check_auto_replacement(text).await
    }

    async fn auto_replacement_target(&self, text: &str) -> DeviceResult<Option<ReplacementTarget>> {
        self.inner.auto_replacement_target(text).await
    }

    async fn replace_text_in_app(&self, text: &str, target: ReplacementTarget) -> DeviceResult<()> {
        self.inner.replace_text_in_app(text, target).await
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        self.inner.type_text(text).await
    }

    async fn type_text_routed(&self, text: &str, route: TypingRoute) -> DeviceResult<()> {
        self.inner.type_text_routed(text, route).await
    }

    async fn replace_text(&self, text: &str) -> DeviceResult<()> {
        self.inner.replace_text(text).await
    }

    async fn ime_action(&self) -> DeviceResult<()> {
        self.inner.ime_action().await
    }

    async fn ime_layout(&self) -> DeviceResult<KeyboardLayout> {
        self.inner.ime_layout().await
    }

    async fn press_button(&self, button: HardwareButton) -> DeviceResult<()> {
        self.inner.press_button(button).await
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        self.inner.hold_button(button, duration).await
    }

    async fn rotate_crown(&self, amount: f64, duration: Duration) -> DeviceResult<()> {
        self.inner.rotate_crown(amount, duration).await
    }

    async fn posture_state(&self) -> DeviceResult<PostureState> {
        self.inner.posture_state().await
    }

    async fn fold(&self, request: FoldRequest) -> DeviceResult<()> {
        self.inner.fold(request).await
    }

    async fn perform(&self, action: SystemAction) -> DeviceResult<()> {
        self.inner.perform(action).await
    }

    async fn hit_test(&self, point: Point) -> DeviceResult<Option<UiElement>> {
        Ok(self
            .inner
            .hit_test(self.native_point(point))
            .await?
            .map(|node| self.upright_tree(node)))
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        Ok(self.upright_tree(self.inner.ui_tree().await?))
    }

    async fn ui_tree_for_target(&self) -> DeviceResult<UiElement> {
        Ok(self.upright_tree(self.inner.ui_tree_for_target().await?))
    }

    async fn accessibility_hit(&self, at: Point) -> DeviceResult<Option<UiElement>> {
        let hit = self.inner.accessibility_hit(self.native_point(at)).await?;
        if self.inner.orientation() != self.orientation {
            return Err(DeviceError::OperationFailed(
                "The display rotated. Read the UI tree again.".into(),
            ));
        }
        Ok(hit.map(|element| self.upright_tree(element)))
    }

    async fn choose_tap(&self, intent: &str, controls: &[String]) -> TapDecision {
        self.inner.choose_tap(intent, controls).await
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        self.inner.installed_apps().await
    }

    async fn foreground_app(&self) -> DeviceResult<Option<AppInfo>> {
        self.inner.foreground_app().await
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        self.inner.launch_app(bundle_id, options).await
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        self.inner.terminate_app(bundle_id).await
    }

    async fn install_app(&self, path: &Path) -> DeviceResult<()> {
        self.inner.install_app(path).await
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        self.inner.uninstall_app(bundle_id).await
    }

    async fn clear_app_data(&self, bundle_id: &str) -> DeviceResult<()> {
        self.inner.clear_app_data(bundle_id).await
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        self.inner.open_url(url).await
    }

    async fn download_app_data(&self, bundle_id: &str, directory: &Path) -> DeviceResult<PathBuf> {
        self.inner.download_app_data(bundle_id, directory).await
    }

    async fn diagnostic_reports(&self) -> DeviceResult<Vec<DiagnosticReport>> {
        self.inner.diagnostic_reports().await
    }

    async fn read_diagnostic_report(&self, id: &str) -> DeviceResult<Vec<u8>> {
        self.inner.read_diagnostic_report(id).await
    }

    async fn recent_logs(
        &self,
        filter: &LogFilter,
        interval: Duration,
        limit: u32,
    ) -> DeviceResult<Vec<LogEntry>> {
        self.inner.recent_logs(filter, interval, limit).await
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        self.inner.settings().await
    }

    async fn settings_support(&self) -> DeviceSettingsSupport {
        self.inner.settings_support().await
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        self.inner.apply_setting(setting).await
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        self.inner.set_simulated_location(location).await
    }

    async fn play_route(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        self.inner.play_route(route, speed).await
    }

    async fn send_push_notification(&self, payload: &[u8], bundle_id: &str) -> DeviceResult<()> {
        self.inner.send_push_notification(payload, bundle_id).await
    }

    async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        bundle_id: Option<&str>,
    ) -> DeviceResult<()> {
        self.inner
            .change_permission(change, service, bundle_id)
            .await
    }

    async fn set_status_bar_override(
        &self,
        status_bar: Option<&StatusBarOverride>,
    ) -> DeviceResult<()> {
        self.inner.set_status_bar_override(status_bar).await
    }

    async fn reset_keychain(&self) -> DeviceResult<()> {
        self.inner.reset_keychain().await
    }

    async fn system_back(&self) -> DeviceResult<()> {
        self.inner.system_back().await
    }

    async fn hide_keyboard(&self) -> DeviceResult<KeyboardDismissal> {
        self.inner.hide_keyboard().await
    }

    async fn toggle_keyboard(&self) -> DeviceResult<()> {
        self.inner.toggle_keyboard().await
    }

    async fn has_recent_keyboard(&self) -> DeviceResult<bool> {
        self.inner.has_recent_keyboard().await
    }

    async fn reset_recent_keyboard(&self) -> DeviceResult<()> {
        self.inner.reset_recent_keyboard().await
    }

    async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        self.inner.running_apps().await
    }

    async fn list_app_permissions(
        &self,
        bundle_id: Option<&str>,
    ) -> DeviceResult<serde_json::Value> {
        self.inner.list_app_permissions(bundle_id).await
    }

    async fn set_ca_debug(&self, option: &str, enabled: bool) -> DeviceResult<()> {
        self.inner.set_ca_debug(option, enabled).await
    }

    async fn simulate_memory_warning(&self) -> DeviceResult<()> {
        self.inner.simulate_memory_warning().await
    }

    async fn device_utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        self.inner.device_utility(request).await
    }

    async fn send_emulator_event(&self, event: &EmulatorEvent) -> DeviceResult<()> {
        self.inner.send_emulator_event(event).await
    }

    async fn add_media(&self, paths: &[String]) -> DeviceResult<()> {
        self.inner.add_media(paths).await
    }

    async fn paste_text(&self, text: &str, insert: bool) -> DeviceResult<()> {
        self.inner.paste_text(text, insert).await
    }

    fn clipboard_unavailable(&self) -> Option<String> {
        self.inner.clipboard_unavailable()
    }

    async fn clipboard_text(&self) -> DeviceResult<String> {
        self.inner.clipboard_text().await
    }

    async fn set_clipboard_text(&self, text: &str) -> DeviceResult<()> {
        self.inner.set_clipboard_text(text).await
    }

    async fn copy_selection(&self, cut: bool) -> DeviceResult<Option<String>> {
        self.inner.copy_selection(cut).await
    }

    async fn pasteboard_text(&self) -> DeviceResult<Option<String>> {
        self.inner.pasteboard_text().await
    }

    async fn list_emulator_snapshots(
        &self,
    ) -> DeviceResult<Vec<crate::snapshot::EmulatorSnapshot>> {
        self.inner.list_emulator_snapshots().await
    }

    async fn save_emulator_snapshot(
        &self,
        name: &str,
    ) -> DeviceResult<crate::snapshot::EmulatorSnapshot> {
        self.inner.save_emulator_snapshot(name).await
    }

    async fn load_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        self.inner.load_emulator_snapshot(name).await
    }

    async fn delete_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        self.inner.delete_emulator_snapshot(name).await
    }

    async fn get_camera_feed(&self) -> DeviceResult<CameraFeedReport> {
        self.inner.get_camera_feed().await
    }

    async fn set_camera_mirror(&self, mirror: &str) -> DeviceResult<()> {
        self.inner.set_camera_mirror(mirror).await
    }

    async fn list_cameras(&self) -> DeviceResult<Vec<crate::camera::MacCamera>> {
        self.inner.list_cameras().await
    }

    async fn set_camera_feed(
        &self,
        source: Option<&CameraSource>,
    ) -> DeviceResult<CameraFeedReport> {
        self.inner.set_camera_feed(source).await
    }

    async fn launch_app_with_camera(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        self.inner.launch_app_with_camera(bundle_id, options).await
    }

    async fn user_defaults(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        self.inner.user_defaults(bundle_id, domain).await
    }

    async fn set_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
        value: &serde_json::Value,
    ) -> DeviceResult<()> {
        self.inner
            .set_user_default(bundle_id, domain, key, value)
            .await
    }

    async fn remove_user_default(
        &self,
        bundle_id: &str,
        domain: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        self.inner.remove_user_default(bundle_id, domain, key).await
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        self.inner.locale().await
    }

    async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        self.inner.set_locale(locale).await
    }

    async fn list_app_files(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        self.inner.list_app_files(bundle_id, container, path).await
    }

    async fn app_file_info(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        self.inner.app_file_info(bundle_id, container, path).await
    }

    async fn pull_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        destination: &Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        self.inner
            .pull_app_file(bundle_id, container, path, destination, limit)
            .await
    }

    async fn push_app_file(
        &self,
        bundle_id: &str,
        container: &AppContainer,
        path: &str,
        source: &Path,
    ) -> DeviceResult<()> {
        self.inner
            .push_app_file(bundle_id, container, path, source)
            .await
    }
}
