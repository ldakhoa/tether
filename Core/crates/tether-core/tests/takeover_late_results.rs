//! A takeover while an agent is finding its first target or reading its last screen.
mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use tether_core::device_holds::DeviceHolds;
use tether_core::goal::{Conversation, ModelError, ModelSetup, ModelStarter, Piece};
use tether_core::host::ApprovalDecision;
use tether_core::model::{
    AppInfo, AppLaunchOptions, Capabilities, DeviceDescriptor, DeviceResult, EncodedScreenshot,
    HardwareButton, Point, Rect, ScreenshotRequest, TouchPhase, UiElement,
};
use tether_core::settings::DeviceSettingsState;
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

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        self.wait().await;
        self.phone.settings().await
    }

    async fn hold_button(&self, button: HardwareButton, duration: Duration) -> DeviceResult<()> {
        self.phone.hold_button(button, duration).await?;
        sleep(duration).await;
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
            sleep(Duration::from_millis(50)).await;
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
        if !search {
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
async fn a_late_batch_result_keeps_the_app_operation_once() {
    for (tool, receipt) in [
        ("install_app", "Installed Notes.app on Fake iPhone."),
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
