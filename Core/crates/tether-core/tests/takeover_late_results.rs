//! A takeover while an agent is finding its first target or reading its last screen.
mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::app_files::{AppContainer, AppFileEntry};
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use tether_core::device_holds::DeviceHolds;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::host::ApprovalDecision;
use tether_core::model::{
    AppInfo, AppLaunchOptions, Capabilities, DeviceDescriptor, DeviceResult, EncodedScreenshot,
    HardwareButton, Point, Rect, ScreenshotRequest, TouchPhase, UiElement,
};
use tether_core::settings::{DeviceSetting, DeviceSettingsState};
use tether_core::snapshot::{EmulatorSnapshot, SnapshotStatus};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession};
use tether_core::tools::{Content, ToolFailure, ToolOutput};
use tokio::time::sleep;

const DEVICE: &str = "FAKE-IPHONE";
const TAKEN: &str = "Fake iPhone is in use by Someone.";
const PRIVATE: &str = "Private label";

#[derive(Default)]
struct Holder(AtomicBool);

#[async_trait]
impl DeviceHolds for Holder {
    async fn agent_call(&self, id: &str) -> Result<(), String> {
        assert_eq!(id, DEVICE);
        if self.0.load(Ordering::SeqCst) {
            Err(TAKEN.into())
        } else {
            Ok(())
        }
    }

    async fn claim_work(
        self: Arc<Self>,
        id: &str,
    ) -> Result<Arc<dyn tether_core::device_holds::WorkPermit>, String> {
        self.agent_call(id).await?;
        Ok(Arc::new(common::ScriptedHold(self, id.to_owned())))
    }

    async fn release(&self, _: &str) -> bool {
        false
    }
}

fn screen(labels: &[&str]) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(
        labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                UiElement::new("Button", Rect::new(25., 400. + 60. * i as f64, 150., 40.))
                    .label(*label)
            })
            .collect(),
    )
}

fn touches(phone: &FakeSession) -> usize {
    phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

/// Delay the next selected read or app operation. A model can also request the delay
/// after it sees its first screen.
#[derive(Clone)]
struct SlowPhone {
    lost_reply: bool,
    phone: Arc<FakeSession>,
    delay: Arc<AtomicBool>,
}

impl SlowPhone {
    async fn wait(&self) {
        if self.delay.swap(false, Ordering::SeqCst) {
            sleep(Duration::from_secs(2)).await;
        }
    }
}

#[async_trait]
impl DeviceBackend for SlowPhone {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.phone.device()])
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        assert_eq!(id, DEVICE);
        assert!(self.delay.swap(false, Ordering::SeqCst), "shut down twice");
        sleep(Duration::from_secs(2)).await;
        Ok(())
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, DEVICE);
        Ok(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceSession for SlowPhone {
    fn device(&self) -> DeviceDescriptor {
        self.phone.device()
    }

    fn capabilities(&self) -> Capabilities {
        self.phone.capabilities()
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        self.wait().await;
        self.phone.ui_tree().await
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        self.wait().await;
        self.phone.screenshot(request).await
    }

    async fn installed_apps(&self) -> DeviceResult<Vec<AppInfo>> {
        self.wait().await;
        self.phone.installed_apps().await
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        self.phone.apply_setting(setting).await
    }

    // Only the readback is slow. The separate preparation cases hold up
    // settings_support instead and require that nothing is sent.
    async fn settings_support(&self) -> tether_core::settings::DeviceSettingsSupport {
        self.phone.settings_support().await
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        self.wait().await;
        self.phone.settings().await
    }

    // A Mac can play the whole gesture in a single request. Once sent, it
    // finishes even when the caller asks to cancel during the hold.
    async fn swipe(&self, from: Point, to: Point, duration: Duration) -> DeviceResult<()> {
        self.phone.send_touch(TouchPhase::Began, from).await?;
        sleep(duration).await;
        self.phone.send_touch(TouchPhase::Ended, to).await?;
        if self.lost_reply {
            return Err(tether_core::model::DeviceError::OperationFailed(
                PRIVATE.into(),
            ));
        }
        Ok(())
    }

    async fn long_press(&self, point: Point, duration: Duration) -> DeviceResult<()> {
        self.swipe(point, point, duration).await
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        self.phone.hold_button(button, duration).await?;
        sleep(duration).await;
        Ok(())
    }

    async fn open_url(&self, url: &str) -> DeviceResult<()> {
        self.phone.open_url(url).await?;
        self.wait().await;
        Ok(())
    }

    async fn app_file_info(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        let info = self.phone.app_file_info(app, container, path).await?;
        if info.is_some() {
            self.wait().await;
        }
        Ok(info)
    }

    async fn pull_app_file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        dest: &std::path::Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        self.phone
            .pull_app_file(app, container, path, dest, limit)
            .await
    }

    async fn push_app_file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        file: &std::path::Path,
    ) -> DeviceResult<()> {
        self.phone.push_app_file(app, container, path, file).await
    }

    async fn save_emulator_snapshot(&self, name: &str) -> DeviceResult<EmulatorSnapshot> {
        let saved = self.phone.save_emulator_snapshot(name).await?;
        self.wait().await;
        Ok(saved)
    }

    async fn load_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        self.phone.load_emulator_snapshot(name).await?;
        self.wait().await;
        Ok(())
    }

    async fn delete_emulator_snapshot(&self, name: &str) -> DeviceResult<()> {
        self.phone.delete_emulator_snapshot(name).await?;
        self.wait().await;
        Ok(())
    }

    async fn terminate_app(&self, bundle_id: &str) -> DeviceResult<()> {
        self.phone.terminate_app(bundle_id).await?;
        self.wait().await;
        Ok(())
    }

    async fn clear_app_data(&self, bundle_id: &str) -> DeviceResult<()> {
        self.phone.clear_app_data(bundle_id).await?;
        self.wait().await;
        Ok(())
    }

    async fn install_app(&self, path: &std::path::Path) -> DeviceResult<()> {
        self.phone.install_app(path).await?;
        self.wait().await;
        Ok(())
    }

    async fn uninstall_app(&self, bundle_id: &str) -> DeviceResult<()> {
        self.phone.uninstall_app(bundle_id).await?;
        self.wait().await;
        Ok(())
    }

    async fn launch_app(
        &self,
        bundle_id: &str,
        options: &AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        self.phone.launch_app(bundle_id, options).await?;
        let run = self.phone.launches().len();
        self.phone.set_ui_tree(screen(&["Opened", "Next"]));
        self.delay.store(run == 2, Ordering::SeqCst);
        Ok(Some(7000 + run as i32))
    }

    async fn send_touch(&self, phase: TouchPhase, point: Point) -> DeviceResult<()> {
        self.phone.send_touch(phase, point).await
    }
}

#[derive(Clone)]
struct Model {
    sent: Arc<Mutex<Vec<String>>>,
    delay: Option<Arc<AtomicBool>>,
    command: &'static str,
    reply: Option<&'static str>,
    slow_send_failure: bool,
}

#[async_trait]
impl ModelStarter for Model {
    async fn start(&self, _: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        Ok(Box::new(self.clone()))
    }
}

#[async_trait]
impl Conversation for Model {
    async fn send(&mut self, message: &str) -> Result<(), ModelError> {
        if self.slow_send_failure {
            self.sent.lock().unwrap().push(message.into());
            sleep(Duration::from_secs(2)).await;
            return Err(ModelError::Turn("Send failed.".into()));
        }
        let mut sent = self.sent.lock().unwrap();
        sent.push(message.into());
        self.reply = Some(if sent.len() == 1 {
            if let Some(delay) = &self.delay {
                delay.store(true, Ordering::SeqCst);
            }
            self.command
        } else {
            "done \"Finished\""
        });
        Ok(())
    }

    async fn next(&mut self) -> Result<Piece, ModelError> {
        Ok(self
            .reply
            .take()
            .map_or(Piece::End, |text| Piece::Text(text.into())))
    }
}

struct Agent {
    h: Harness,
    phone: Arc<FakeSession>,
    holder: Arc<Holder>,
    model: Arc<Model>,
}

impl Agent {
    fn new(command: &'static str, slow: Option<SlowPhone>) -> Self {
        let holder = Arc::new(Holder::default());
        let model = Arc::new(Model {
            sent: Default::default(),
            delay: slow.as_ref().map(|s| s.delay.clone()),
            command,
            reply: None,
            slow_send_failure: false,
        });
        let h = Harness::with(vec![], |host| {
            host.holds = Some(holder.clone());
            if let Some(slow) = &slow {
                host.registry = DeviceRegistry::new(vec![Arc::new(slow.clone())]);
            }
            host.goals.set_enabled(true);
            host.goals.set_starter(Some(model.clone()));
        });
        h.session.keep_to_device_holds();
        h.session.identify_software("claude-code");
        let phone = slow.map_or_else(|| h.phone(), |s| s.phone);
        phone.set_ui_tree(screen(&["One", "Two", "Three"]));
        Self {
            h,
            phone,
            holder,
            model,
        }
    }

    fn slow(command: &'static str) -> Self {
        Self::new(
            command,
            Some(SlowPhone {
                lost_reply: false,
                phone: FakeBackend::new().fake_session(DEVICE).unwrap(),
                delay: Arc::new(AtomicBool::new(command.is_empty())),
            }),
        )
    }

    async fn take_during_read(&self) {
        sleep(Duration::from_millis(850)).await;
        assert!(!self.model.delay.as_ref().unwrap().load(Ordering::SeqCst));
        self.holder.0.store(true, Ordering::SeqCst);
        self.phone.set_ui_tree(screen(&["Wanted", PRIVATE]));
        self.phone.set_screen_image(vec![1, 2, 3]);
    }

    async fn assert_fresh_diff(&self) {
        self.holder.0.store(false, Ordering::SeqCst);
        self.phone.set_ui_tree(screen(&["One", "Two", "Three"]));
        let diff = self
            .h
            .text(
                "tap",
                json!({"device":DEVICE, "label":"One", "return_diff":true, "format":"json"}),
            )
            .await;
        assert!(!diff.contains(PRIVATE), "{diff}");
        let value: Value = serde_json::from_str(&diff).unwrap();
        assert_eq!(value["diff"]["removed"], json!([]), "{diff}");
        assert_eq!(
            value["diff"]["added"].as_array().unwrap().len(),
            3,
            "{diff}"
        );
    }

    async fn call(
        &self,
        path: &str,
        tool: &str,
        mut args: Value,
    ) -> Result<ToolOutput, ToolFailure> {
        let mut request = match path {
            "run_goal" => json!({"goal":"Find Wanted"}),
            "run_steps" => json!({"commands": self.model.command}),
            "batch" => {
                json!({"steps":[{"tool":tool,"arguments":args}],"return_ui":args["return_ui"] == true})
            }
            _ => args.take(),
        };
        request["device"] = json!(DEVICE);
        self.h
            .call(if path == "direct" { tool } else { path }, request)
            .await
    }
}

fn refused(reply: Result<ToolOutput, ToolFailure>) -> String {
    let text = match reply {
        Ok(output) => {
            assert!(output.is_error, "{}", output.joined_text());
            assert!(output.content.iter().all(|c| matches!(c, Content::Text(_))));
            output.joined_text()
        }
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(text.contains(TAKEN), "{text}");
    assert!(!text.contains(PRIVATE), "{text}");
    text
}

const PATHS: [&str; 4] = ["direct", "batch", "run_steps", "run_goal"];

#[tokio::test(start_paused = true)]
async fn a_target_that_appears_late_is_tapped_once_while_the_agents_hold_the_device() {
    for path in PATHS {
        let a = Agent::new("tap \"Wanted\"", None);
        let appear = async {
            sleep(Duration::from_millis(1600)).await;
            a.phone.set_ui_tree(screen(&["Wanted"]));
        };
        let (reply, ()) = tokio::join!(a.call(path, "tap", json!({"label":"Wanted"})), appear);
        let output = reply.unwrap();
        assert!(!output.is_error, "{path}: {}", output.joined_text());
        assert_eq!(touches(&a.phone), 1, "{path}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_target_that_only_appears_after_takeover_gets_no_tap() {
    for path in PATHS {
        let a = Agent::new("tap \"Wanted\"", None);
        let person = async {
            sleep(Duration::from_millis(250)).await;
            assert_eq!(touches(&a.phone), 0);
            a.holder.0.store(true, Ordering::SeqCst);
            sleep(Duration::from_millis(1350)).await;
            a.phone.set_ui_tree(screen(&["Wanted", PRIVATE]));
        };
        let (reply, ()) = tokio::join!(a.call(path, "tap", json!({"label":"Wanted"})), person);
        assert_eq!(touches(&a.phone), 0, "{path}: {reply:?}");
        let text = refused(reply);
        assert!(!text.contains("420") && !text.contains("Tapped"), "{text}");
        if path == "run_goal" {
            assert!(text.starts_with("Status: taken"), "{text}");
            assert_eq!(a.model.sent.lock().unwrap().len(), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_first_field_gets_neither_tapped_nor_typed_into_after_takeover() {
    let a = Agent::slow("");
    let (reply, ()) = tokio::join!(
        a.call(
            "direct",
            "fill",
            json!({"fields":[{"label":"Wanted","text":"example"}]})
        ),
        a.take_during_read()
    );
    assert_eq!(touches(&a.phone), 0, "{reply:?}");
    refused(reply);
}

#[tokio::test(start_paused = true)]
async fn the_first_repetition_checks_again_after_its_initial_read() {
    let a = Agent::slow("");
    let (reply, ()) = tokio::join!(
        a.h.call("batch", json!({"device":DEVICE,"steps":[{"tool":"tap","x":50,"y":70,"repeat_until":{"label":"End","max_times":1}}]})),
        a.take_during_read()
    );
    assert_eq!(touches(&a.phone), 0, "{reply:?}");
    assert!(refused(reply).contains("before step 1"));
}

#[tokio::test(start_paused = true)]
async fn a_slow_screen_read_is_withheld_and_cannot_supply_a_diff() {
    for args in [
        json!({"refs":true, "format":"json"}),
        json!({}),
        json!({"reading_order":true}),
    ] {
        let a = Agent::slow("");
        let (reply, ()) = tokio::join!(a.call("direct", "describe_ui", args), a.take_during_read());
        refused(reply);
        a.assert_fresh_diff().await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_capture_cannot_return_an_image_or_save_it_to_disk() {
    for tool in ["save_screenshot", "screenshot", "watch_frame"] {
        let a = Agent::slow("");
        let file = a.h.home.join("screen.png");
        let args = if tool == "save_screenshot" {
            json!({"path":file})
        } else {
            json!({})
        };
        let (reply, ()) = tokio::join!(a.call("direct", tool, args), a.take_during_read());
        assert!(!file.exists(), "{tool}: {reply:?}");
        refused(reply);
    }
}

#[tokio::test(start_paused = true)]
async fn a_slow_agent_review_cannot_publish_files_or_refs() {
    let a = Agent::slow("");
    let (reply, ()) = tokio::join!(
        a.call(
            "direct",
            "save_review",
            json!({"notes":[{"text":"Example"}],"format":"json"})
        ),
        a.take_during_read()
    );
    assert!(
        a.h.host.reviews.list(None, false, 10).is_empty(),
        "{reply:?}"
    );
    assert!(refused(reply).contains("screen_withheld"));
    a.assert_fresh_diff().await;
}

async fn delayed_goal_read(command: &'static str) {
    let a = Agent::slow(command);
    let (reply, ()) = tokio::join!(a.call("run_goal", "", json!({})), a.take_during_read());
    {
        let sent = a.model.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(!sent[0].contains(PRIVATE));
    }
    let text = refused(reply);
    assert!(
        text.starts_with("Status: taken") && !text.contains("@e"),
        "{text}"
    );
    a.assert_fresh_diff().await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_final_read_cannot_confirm_a_goal_after_takeover() {
    delayed_goal_read("done \"Finished\"").await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_read_after_an_empty_reply_never_reaches_the_model() {
    delayed_goal_read("\n").await;
}

async fn observed(search: bool, take: bool) {
    for path in PATHS {
        let (tool, command, args) = if search {
            (
                "scroll",
                "scroll down until \"Wanted\"",
                json!({"direction":"down","until":"Wanted"}),
            )
        } else {
            (
                "launch_app",
                "launch \"com.example.Notes\"",
                json!({"bundle_id":"com.example.Notes"}),
            )
        };
        let a = Agent::new(command, None);
        a.phone.set_tree_process_ids(&[77]);
        a.phone.set_launches_stay_behind(true);
        let change = async {
            if search {
                // Exercise withholding the count of multiple drags. The next drag
                // cannot start after a takeover, so take during the second one.
                for _ in 0..200 {
                    if touches(&a.phone) >= 2 {
                        break;
                    }
                    sleep(Duration::from_millis(5)).await;
                }
            } else {
                sleep(Duration::from_millis(50)).await;
            }
            a.holder.0.store(take, Ordering::SeqCst);
            sleep(Duration::from_millis(1050)).await;
            a.phone.set_ui_tree(screen(&["Wanted", PRIVATE]));
        };
        let mut args = args;
        args["return_ui"] = json!(true);
        args["format"] = json!("json");
        let (reply, ()) = tokio::join!(a.call(path, tool, args), change);
        if search {
            assert!(touches(&a.phone) >= 2, "{path}: {reply:?}");
        } else {
            assert_eq!(a.phone.launches().len(), 1, "{path}");
        }
        let outcome = if search {
            "is visible after"
        } else {
            "had not drawn"
        };
        if !take {
            let output = reply.unwrap();
            assert!(
                !output.is_error && output.joined_text().contains(outcome),
                "{path}: {output:?}"
            );
            continue;
        }
        let text = refused(reply);
        assert!(
            !text.contains(outcome) && !text.contains("drag") && !text.contains("5 s"),
            "{path}: {text}"
        );
        if search {
            assert_eq!(
                text.matches("Sent a scroll for the search.").count(),
                1,
                "{text}"
            );
        } else {
            assert!(
                text.contains("Launched com.example.Notes (pid 4242)."),
                "{path}: {text}"
            );
        }
        if path == "run_goal" {
            assert!(text.starts_with("Status: taken"), "{text}");
            assert_eq!(a.model.sent.lock().unwrap().len(), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_observed_launch_withholds_whether_the_app_drew() {
    observed(false, true).await;
}

#[tokio::test(start_paused = true)]
async fn a_scroll_search_that_never_dragged_has_no_input_receipt() {
    for path in ["direct", "batch"] {
        let a = Agent::slow("");
        let args = json!({"direction":"down","until":"Wanted","format":"json","return_ui":true});
        let (reply, ()) = tokio::join!(a.call(path, "scroll", args), a.take_during_read());
        assert_eq!(touches(&a.phone), 0);
        let text = refused(reply);
        let reply: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
        assert!(reply.get("action").is_none(), "{text}");
        assert!(reply["screen_withheld"].is_string(), "{text}");
        assert!(!text.contains("Wanted"), "{text}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_successful_scroll_withholds_the_match_and_number_of_drags() {
    observed(true, true).await;
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_holder_gets_the_launch_and_scroll_outcomes() {
    observed(false, false).await;
    observed(true, false).await;
}

#[tokio::test(start_paused = true)]
async fn a_batch_keeps_the_requested_json_format_for_a_withheld_description() {
    let a = Agent::slow("");
    let (reply, ()) = tokio::join!(
        a.call("batch", "describe_ui", json!({"format":"json","refs":true})),
        a.take_during_read()
    );
    let text = refused(reply);
    let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(value["stopped"], "Stopped at step 1 of 1 (describe_ui).");
    assert!(value["screen_withheld"].as_str().unwrap().contains(TAKEN));
    assert_eq!(value.as_object().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn an_observed_edit_reports_only_the_input_already_sent() {
    for (tool, args) in [
        ("type_text", json!({"text":"abc"})),
        ("fill", json!({"fields":[{"label":"One","text":"abc"}]})),
    ] {
        for submit in [false, true] {
            let a = Agent::new("", None);
            let mut args = args.clone();
            args["submit"] = json!(submit);
            args["wait_for"] = json!({"label":"Wanted","timeout_ms":3000});
            args["return_ui"] = json!(true);
            args["format"] = json!("json");
            let take = async {
                sleep(Duration::from_millis(800)).await;
                assert!(
                    a.phone
                        .events()
                        .iter()
                        .any(|e| matches!(e, FakeEvent::Key(..)))
                );
                a.holder.0.store(true, Ordering::SeqCst);
                sleep(Duration::from_millis(600)).await;
                a.phone.set_ui_tree(screen(&["Wanted", PRIVATE]));
            };
            let (reply, ()) = tokio::join!(a.call("batch", tool, args), take);
            let text = refused(reply);
            let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
            let action = value["action"].as_str().unwrap_or_else(|| panic!("{text}"));
            assert!(action.contains("Sent"), "{text}");
            assert_eq!(action.contains("Return"), submit, "{text}");
            assert!(!text.contains("abc") && !text.contains("Wanted"), "{text}");
            assert!(value["screen_withheld"].is_string());
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_repeated_launch_reports_the_last_dispatched_process() {
    let a = Agent::slow("launch");
    let take = async {
        for _ in 0..100 {
            if a.phone.launches().len() == 2 {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(a.phone.launches().len(), 2);
        a.holder.0.store(true, Ordering::SeqCst);
    };
    let (reply, ()) = tokio::join!(
        a.h.call(
            "batch",
            json!({"device":DEVICE, "steps":[
                {"tool":"launch_app","bundle_id":"com.example.Notes",
                 "repeat_until":{"label":"Done","max_times":2}}
            ]})
        ),
        take
    );
    let text = refused(reply);
    assert!(
        text.contains("pid 7002") && !text.contains("pid 7001"),
        "{text}"
    );
    assert_eq!(a.phone.launches().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_late_swipe_or_hold_keeps_its_only_receipt_without_a_screen_request() {
    for (tool, args, receipt) in [
        (
            "swipe",
            json!({"from_x":80,"from_y":350,"to_x":80,"to_y":170,"duration_ms":1500}),
            "Swiped from (80, 350) to (80, 170) in 1500 ms.",
        ),
        (
            "press_button",
            json!({"button":"home","hold_ms":1500}),
            "Held the home button for 1500 ms.",
        ),
    ] {
        for path in ["direct", "batch"] {
            for take in [false, true] {
                let a = Agent::slow("");
                let sent = || {
                    touches(&a.phone)
                        + a.phone
                            .events()
                            .iter()
                            .filter(|e| matches!(e, FakeEvent::HeldButton(..)))
                            .count()
                };
                let change = async {
                    sleep(Duration::from_millis(750)).await;
                    assert_eq!(sent(), 1, "{path} {tool}");
                    if take {
                        a.holder.0.store(true, Ordering::SeqCst);
                    }
                };
                let (reply, ()) = tokio::join!(a.call(path, tool, args.clone()), change);
                assert_eq!(sent(), 1, "{path} {tool}");
                let text = if take {
                    refused(reply)
                } else {
                    let output = reply.unwrap();
                    assert!(!output.is_error, "{output:?}");
                    output.joined_text()
                };
                assert_eq!(text.matches(receipt).count(), 1, "{path} {tool}: {text}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_read_keeps_the_requested_format_without_a_screen_request() {
    for tool in ["list_apps", "get_device_settings"] {
        for path in ["direct", "batch"] {
            for format in ["text", "json"] {
                let a = Agent::slow("");
                let (reply, ()) = tokio::join!(
                    a.call(path, tool, json!({"format":format})),
                    a.take_during_read()
                );
                let text = refused(reply);
                let stopped = format!("Stopped at step 1 of 1 ({tool}).");
                let why = format!(
                    "How it ended is not shown: the device is no longer the agents' to use. {TAKEN}"
                );
                let expected = match (path, format) {
                    ("batch", "json") => {
                        json!({"stopped":stopped,"outcome_withheld":why}).to_string()
                    }
                    ("batch", _) => format!("{stopped}\n{why}"),
                    (_, "json") => json!({"outcome_withheld":why}).to_string(),
                    _ => why,
                };
                assert_eq!(text, expected, "{path} {tool} {format}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_setting_keeps_the_request_without_its_readback() {
    for path in ["direct", "batch"] {
        for take in [false, true] {
            let a = Agent::slow("");
            let args = json!({"setting":"reduce_motion","value":true});
            let person = async {
                if take {
                    a.take_during_read().await;
                }
            };
            let (answer, ()) = tokio::join!(a.call(path, "set_device_setting", args), person);
            assert_eq!(
                a.phone
                    .events()
                    .iter()
                    .filter(|e| matches!(e, FakeEvent::Setting(DeviceSetting::ReduceMotion(true))))
                    .count(),
                1,
                "{answer:?}"
            );
            if take {
                let text = refused(answer);
                assert_eq!(
                    text.matches("Sent the device setting.").count(),
                    1,
                    "{text}"
                );
                assert!(!text.contains("device reports"), "{text}");
            } else {
                let text = answer.unwrap().joined_text();
                assert!(text.contains("device reports reduce_motion: on"), "{text}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_shutdown_keeps_the_request_once() {
    let a = Agent::slow("");
    let (answer, ()) = tokio::join!(
        a.call("direct", "shutdown_device", json!({})),
        a.take_during_read()
    );
    let text = refused(answer);
    assert_eq!(
        text.matches("Sent the shutdown request.").count(),
        1,
        "{text}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_late_batch_result_keeps_the_app_operation_once() {
    for (tool, receipt) in [
        ("install_app", "Installed Notes.app on Fake iPhone."),
        ("open_url", "Sent the request to open a URL."),
        ("write_app_file", "Sent the write_app_file request."),
        (
            "uninstall_app",
            "Uninstalled com.example.Notes from Fake iPhone.",
        ),
        ("terminate_app", "Terminated com.example.Notes."),
        (
            "clear_app_data",
            "Cleared data for com.example.Notes on Fake iPhone. The app is still installed.",
        ),
    ] {
        for batch in [false, true] {
            let holder = Arc::new(Holder::default());
            let phone = FakeBackend::new().fake_session(DEVICE).unwrap();
            let slow = SlowPhone {
                lost_reply: false,
                phone: phone.clone(),
                delay: Arc::new(AtomicBool::new(true)),
            };
            let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], |host| {
                host.holds = Some(holder.clone());
                host.registry = DeviceRegistry::new(vec![Arc::new(slow)]);
            });
            h.session.keep_to_device_holds();
            let args = if tool == "install_app" {
                let app = h.home.join("Notes.app");
                std::fs::create_dir(&app).unwrap();
                json!({"path":app})
            } else if tool == "open_url" {
                json!({"url":"https://example.com"})
            } else if tool == "write_app_file" {
                phone.set_app_files_supported(true);
                json!({"bundle_id":"com.example.Notes","path":"Documents/new.txt","content":PRIVATE})
            } else {
                json!({"bundle_id":"com.example.Notes"})
            };
            let (name, mut request) = if batch {
                ("batch", json!({"steps":[{"tool":tool,"arguments":args}]}))
            } else {
                (tool, args)
            };
            request["device"] = json!(DEVICE);
            let sent = || {
                phone
                    .events()
                    .iter()
                    .filter(|event| {
                        matches!(
                            event,
                            FakeEvent::Install(_)
                                | FakeEvent::OpenUrl(_)
                                | FakeEvent::AppFileWritten(..)
                                | FakeEvent::Uninstall(_)
                                | FakeEvent::Terminate(_)
                                | FakeEvent::ClearAppData(_)
                        )
                    })
                    .count()
            };
            // Clearing app data requires an exact device and its own approval.
            if batch && tool == "clear_app_data" {
                let failure = h.call(name, request).await.unwrap_err();
                assert!(
                    failure
                        .to_string()
                        .contains("clear_app_data cannot run inside a batch."),
                    "{failure}"
                );
                assert_eq!(sent(), 0);
                continue;
            }
            let person = async {
                sleep(Duration::from_millis(850)).await;
                assert_eq!(sent(), 1, "{tool} {batch}");
                holder.0.store(true, Ordering::SeqCst);
            };
            let (reply, ()) = tokio::join!(h.call(name, request), person);
            let all = refused(reply);
            assert_eq!(sent(), 1);
            assert_eq!(all.matches(receipt).count(), 1, "{tool} {batch}: {all}");
        }
    }
}

/// The opening screen can be ready while model startup is still pending.
struct DelayedStarter {
    model: Arc<Model>,
    fail: bool,
}

#[async_trait]
impl ModelStarter for DelayedStarter {
    async fn start(&self, setup: &ModelSetup) -> Result<Box<dyn Conversation>, ModelError> {
        sleep(Duration::from_secs(2)).await;
        if self.fail {
            return Err(ModelError::Start("Could not start the model.".into()));
        }
        self.model.start(setup).await
    }
}

#[tokio::test(start_paused = true)]
async fn a_goal_checks_after_model_startup_before_using_the_opening_screen() {
    for fail in [false, true] {
        for take in [false, true] {
            let a = Agent::new("done \"Finished\"", None);
            a.h.host.goals.set_starter(Some(Arc::new(DelayedStarter {
                model: a.model.clone(),
                fail,
            })));
            let person = async {
                sleep(Duration::from_millis(850)).await;
                assert!(a.model.sent.lock().unwrap().is_empty());
                if take {
                    a.holder.0.store(true, Ordering::SeqCst);
                    a.phone.set_ui_tree(screen(&[PRIVATE]));
                }
            };
            let (reply, ()) = tokio::join!(a.call("run_goal", "", json!({})), person);
            let output = reply.unwrap();
            let all = output.joined_text();
            let sent = a.model.sent.lock().unwrap().len();
            assert_eq!(touches(&a.phone), 0);
            if take {
                assert_eq!(sent, 0, "{all}");
                assert!(
                    output.is_error && all.starts_with("Status: taken\n"),
                    "{all}"
                );
                assert!(all.contains(TAKEN), "{all}");
                assert!(
                    !all.contains("@e") && !all.contains("One") && !all.contains(PRIVATE),
                    "{all}"
                );
                assert!(!all.contains("Could not start the model."), "{all}");
                a.assert_fresh_diff().await;
            } else if fail {
                assert_eq!(sent, 0);
                assert!(
                    output.is_error && all.starts_with("Status: model_error\n"),
                    "{all}"
                );
                assert!(
                    all.contains("Could not start the model.") && all.contains("One"),
                    "{all}"
                );
            } else {
                assert_eq!(sent, 1);
                assert!(
                    !output.is_error && all.starts_with("Status: done\n"),
                    "{all}"
                );
                assert!(all.contains("Finished"), "{all}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_model_send_preserves_a_takeover_while_it_was_pending() {
    for take in [false, true] {
        let a = Agent::new("done \"Finished\"", None);
        let slow = Model {
            slow_send_failure: true,
            ..a.model.as_ref().clone()
        };
        a.h.host.goals.set_starter(Some(Arc::new(slow)));
        let person = async {
            sleep(Duration::from_millis(850)).await;
            assert_eq!(a.model.sent.lock().unwrap().len(), 1);
            if take {
                a.holder.0.store(true, Ordering::SeqCst);
            }
        };
        let (reply, ()) = tokio::join!(a.call("run_goal", "", json!({})), person);
        let output = reply.unwrap();
        let all = output.joined_text();
        assert!(output.is_error);
        assert_eq!(a.model.sent.lock().unwrap().len(), 1);
        assert_eq!(touches(&a.phone), 0);
        if take {
            assert!(
                all.starts_with("Status: taken\n") && all.contains(TAKEN),
                "{all}"
            );
            assert!(
                !all.contains("One") && !all.contains("Send failed."),
                "{all}"
            );
            a.assert_fresh_diff().await;
        } else {
            assert!(
                all.starts_with("Status: model_error\n") && all.contains("Send failed."),
                "{all}"
            );
        }
    }
}

fn path_swipe() -> Value {
    json!({"path":[{"x":50,"y":100},{"x":300,"y":100},{"x":300,"y":500}],
           "duration_ms":3000, "format":"json"})
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_stroke_keeps_one_json_receipt_and_reads_no_screen() {
    for path in ["direct", "batch"] {
        for screen in [false, true] {
            let a = Agent::new("", None);
            let mut args = path_swipe();
            args["return_ui"] = json!(screen);
            let person = async {
                sleep(Duration::from_millis(400)).await;
                assert_eq!(touches(&a.phone), 1);
                a.holder.0.store(true, Ordering::SeqCst);
            };
            let (reply, ()) = tokio::join!(a.call(path, "swipe", args), person);
            let text = refused(reply);
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                value["action"],
                "Started a swipe along a 3-point path from (50, 100) over 3000 ms, stopped partway when the device was taken."
            );
            let key = if screen {
                "screen_withheld"
            } else {
                "outcome_withheld"
            };
            assert!(
                value[key].as_str().is_some_and(|s| s.contains(TAKEN)),
                "{value}"
            );
            assert_eq!(
                value.as_object().unwrap().len(),
                if path == "batch" { 3 } else { 2 }
            );
            assert_eq!(touches(&a.phone), 1);
            assert_eq!(a.phone.touches().last().unwrap().0, TouchPhase::Cancelled);
            assert_eq!(a.phone.tree_reads(), 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_native_gesture_finishes_once_after_refusal_without_a_late_observation() {
    for path in ["direct", "batch"] {
        for (tool, args, receipt) in [
            (
                "swipe",
                json!({"from_x":80,"from_y":350,"to_x":80,"to_y":170,
                "duration_ms":1500,"return_ui":true,"format":"json"}),
                "Swiped from",
            ),
            (
                "long_press",
                json!({"x":80,"y":350,"duration_ms":1500,"settle":true}),
                "Long-pressed",
            ),
        ] {
            let a = Agent::slow("ready");
            let person = async {
                sleep(Duration::from_millis(400)).await;
                assert_eq!(touches(&a.phone), 1);
                a.holder.0.store(true, Ordering::SeqCst);
                let reads = a.phone.tree_reads();
                sleep(Duration::from_millis(600)).await;
                a.holder.0.store(false, Ordering::SeqCst);
                reads
            };
            let (reply, reads) = tokio::join!(a.call(path, tool, args), person);
            let text = refused(reply);
            let value: Value = serde_json::from_str(&text).unwrap();
            assert!(
                value["action"]
                    .as_str()
                    .is_some_and(|s| s.starts_with(receipt)),
                "{text}"
            );
            assert!(value["screen_withheld"].is_string(), "{text}");
            assert_eq!(text.matches(receipt).count(), 1);
            assert_eq!(touches(&a.phone), 1);
            assert_eq!(a.phone.touches().last().unwrap().0, TouchPhase::Ended);
            assert_eq!(a.phone.tree_reads(), reads);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_stroke_lifts_the_finger_and_preserves_caller_cancellation() {
    use tether_core::device::with_cancellation;
    use tokio_util::sync::CancellationToken;

    let a = Agent::new("", None);
    let token = CancellationToken::new();
    let (reply, ()) = tokio::join!(
        with_cancellation(token.clone(), a.call("direct", "swipe", path_swipe())),
        async {
            sleep(Duration::from_millis(400)).await;
            token.cancel();
        }
    );
    assert_eq!(reply, Err(ToolFailure::Cancelled));
    assert_eq!(touches(&a.phone), 1);
    assert_eq!(a.phone.touches().last().unwrap().0, TouchPhase::Cancelled);
    assert_eq!(a.phone.tree_reads(), 0);
}

#[tokio::test(start_paused = true)]
async fn an_app_file_is_not_replaced_if_control_changes_during_the_file_check() {
    for take in [true, false] {
        let holder = Arc::new(Holder::default());
        let phone = FakeBackend::new().fake_session(DEVICE).unwrap();
        phone.add_app_file(
            "com.example.Notes",
            &AppContainer::Data,
            "Documents/note.txt",
            b"before",
        );
        let slow = SlowPhone {
            lost_reply: false,
            phone: phone.clone(),
            delay: Arc::new(AtomicBool::new(true)),
        };
        let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], |host| {
            host.holds = Some(holder.clone());
            host.registry = DeviceRegistry::new(vec![Arc::new(slow.clone())]);
        });
        h.session.keep_to_device_holds();
        let (reply,())=tokio::join!(
            h.call("write_app_file",json!({"device":DEVICE,"bundle_id":"com.example.Notes","path":"Documents/note.txt","content":PRIVATE})),
            async {
                sleep(Duration::from_millis(700)).await;
                assert!(!slow.delay.load(Ordering::SeqCst));
                holder.0.store(take,Ordering::SeqCst);
            }
        );
        assert_eq!(
            phone
                .events()
                .iter()
                .filter(|e| matches!(e, FakeEvent::AppFileWritten(..)))
                .count(),
            usize::from(!take),
            "{reply:?}"
        );
        if take {
            assert_eq!(refused(reply), TAKEN);
        } else {
            assert!(!reply.unwrap().is_error);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_snapshot_change_is_acknowledged_once_without_the_snapshot_name() {
    for action in ["save", "load", "delete"] {
        let holder = Arc::new(Holder::default());
        let mut device = FakeBackend::new().fake_session(DEVICE).unwrap().device();
        device.kind = tether_core::model::DeviceKind::Emulator;
        device.platform = tether_core::model::DevicePlatform::Android;
        let phone = Arc::new(FakeSession::new(device));
        phone.set_snapshots(Some(if action == "save" {
            vec![]
        } else {
            vec![EmulatorSnapshot {
                id: "sample".into(),
                name: "Sample".into(),
                created_at: None,
                size_bytes: None,
                status: SnapshotStatus::Compatible,
            }]
        }));
        let slow = SlowPhone {
            lost_reply: false,
            phone: phone.clone(),
            delay: Arc::new(AtomicBool::new(true)),
        };
        let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], |host| {
            host.holds = Some(holder.clone());
            host.registry = DeviceRegistry::new(vec![Arc::new(slow.clone())]);
        });
        h.session.keep_to_device_holds();
        let tool = format!("{action}_emulator_snapshot");
        let (reply, ()) = tokio::join!(
            h.call(&tool, json!({"device":DEVICE,"name":"Sample"})),
            async {
                sleep(Duration::from_millis(700)).await;
                assert!(!slow.delay.load(Ordering::SeqCst), "{tool} never ran");
                holder.0.store(true, Ordering::SeqCst);
            }
        );
        let text = refused(reply);
        assert_eq!(
            text.matches(&format!("Sent the {tool} request.")).count(),
            1,
            "{text}"
        );
        assert!(!text.contains("Sample"), "{text}");
        assert_eq!(phone.events().len(), 1);
    }
}

struct SlowManagement {
    device: DeviceDescriptor,
    requests: Mutex<Vec<&'static str>>,
}

#[async_trait]
impl DeviceBackend for SlowManagement {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.device.clone()])
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, DEVICE);
        Ok(Arc::new(FakeSession::new(self.device.clone())))
    }

    async fn shutdown(&self, id: &str) -> DeviceResult<()> {
        assert_eq!(id, DEVICE);
        self.requests.lock().unwrap().push("shutdown");
        sleep(Duration::from_secs(2)).await;
        Ok(())
    }

    async fn delete_device(&self, id: &str) -> DeviceResult<()> {
        assert_eq!(id, DEVICE);
        self.requests.lock().unwrap().push("delete");
        Ok(())
    }

    async fn rename_device(&self, id: &str, _: &str) -> DeviceResult<()> {
        assert_eq!(id, DEVICE);
        self.requests.lock().unwrap().push("rename");
        sleep(Duration::from_secs(2)).await;
        Ok(())
    }

    async fn emulator_configuration(
        &self,
        id: &str,
    ) -> DeviceResult<tether_core::model::EmulatorConfiguration> {
        assert_eq!(id, DEVICE);
        sleep(Duration::from_secs(2)).await;
        Ok(tether_core::model::EmulatorConfiguration {
            name: self.device.name.clone(),
            memory_mb: 2048,
            cores: 2,
            storage_mb: 4096,
            boot: tether_core::model::EmulatorBootOption::Quick,
        })
    }

    async fn configure_emulator(
        &self,
        id: &str,
        _: &tether_core::model::EmulatorConfiguration,
    ) -> DeviceResult<()> {
        assert_eq!(id, DEVICE);
        self.requests.lock().unwrap().push("configure");
        Ok(())
    }
}

async fn manage_during_takeover(
    tool: &str,
    mut args: Value,
    take: bool,
) -> (String, Vec<&'static str>) {
    let holder = Arc::new(Holder::default());
    let mut device = FakeBackend::new().fake_session(DEVICE).unwrap().device();
    if tool == "edit_emulator" {
        device.kind = tether_core::model::DeviceKind::Emulator;
        device.platform = tether_core::model::DevicePlatform::Android;
        device.state = tether_core::model::DeviceState::Shutdown;
    }
    let backend = Arc::new(SlowManagement {
        device,
        requests: Mutex::default(),
    });
    let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], |host| {
        host.holds = Some(holder.clone());
        host.registry = DeviceRegistry::new(vec![backend.clone()]);
    });
    h.session.keep_to_device_holds();
    args["device"] = json!(DEVICE);
    let (reply, ()) = tokio::join!(h.call(tool, args), async {
        sleep(Duration::from_millis(500)).await;
        holder.0.store(take, Ordering::SeqCst);
    });
    let text = if take {
        refused(reply)
    } else {
        let output = reply.unwrap();
        assert!(!output.is_error, "{output:?}");
        output.joined_text()
    };
    let requests = backend.requests.lock().unwrap().clone();
    (text, requests)
}

#[tokio::test(start_paused = true)]
async fn simulator_deletion_stops_after_shutdown_if_the_holder_changes() {
    let (message, sent) = manage_during_takeover("delete_simulator", json!({}), true).await;
    assert_eq!(sent, ["shutdown"]);
    assert_eq!(message.matches("Sent the shutdown request.").count(), 1);
    assert!(!message.contains("delete_simulator"));
    let (_, sent) = manage_during_takeover("delete_simulator", json!({}), false).await;
    assert_eq!(sent, ["shutdown", "delete"]);
}

#[tokio::test(start_paused = true)]
async fn emulator_settings_are_checked_before_writing_even_after_a_slow_read() {
    let (message, sent) = manage_during_takeover("edit_emulator", json!({"cores":3}), true).await;
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(message, TAKEN);
    let (_, sent) = manage_during_takeover("edit_emulator", json!({"cores":3}), false).await;
    assert_eq!(sent, ["configure"]);
    let (message, sent) = manage_during_takeover("edit_emulator", json!({"cores":2}), true).await;
    assert!(sent.is_empty() && !message.contains("Sent"), "{message}");
}

#[tokio::test(start_paused = true)]
async fn a_completed_simulator_rename_keeps_just_the_receipt() {
    let (message, sent) =
        manage_during_takeover("rename_simulator", json!({"name":PRIVATE}), true).await;
    assert_eq!(sent, ["rename"]);
    assert_eq!(message.matches("Sent the rename request.").count(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_gesture_after_takeover_warns_against_replay() {
    for path in ["direct", "batch"] {
        let a = Agent::new(
            "ready",
            Some(SlowPhone {
                phone: FakeBackend::new().fake_session(DEVICE).unwrap(),
                delay: Arc::new(AtomicBool::new(false)),
                lost_reply: true,
            }),
        );
        let args = json!({"from_x":80,"from_y":350,"to_x":80,"to_y":170,"duration_ms":1500,"return_ui":true,"format":"json"});
        let person = async {
            sleep(Duration::from_millis(400)).await;
            assert_eq!(touches(&a.phone), 1);
            a.holder.0.store(true, Ordering::SeqCst);
            a.phone.tree_reads()
        };
        let (reply, reads) = tokio::join!(a.call(path, "swipe", args), person);
        let text = refused(reply);
        let result: Value = serde_json::from_str(&text).unwrap();
        assert!(result["screen_withheld"].is_string(), "{text}");
        let receipt = result["action"].as_str().unwrap_or_default();
        assert!(
            receipt.contains("part or all") && receipt.contains("Do not repeat"),
            "{text}"
        );
        assert_eq!(touches(&a.phone), 1);
        assert_eq!(a.phone.touches().last().unwrap().0, TouchPhase::Ended);
        assert_eq!(a.phone.tree_reads(), reads);
    }
}
