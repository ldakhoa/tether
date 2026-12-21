//! A takeover during a single call, or during a run whose failure text the agent partly wrote:
//! nothing read after the takeover goes back, and nothing the person did not ask for reaches
//! their device. Each case has a twin with an unchanged holder that still gets its result or its
//! one input.
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use common::Harness;
use serde_json::{Value, json};
use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
use tether_core::device_holds::DeviceHolds;
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::{
    Capabilities, DeviceDescriptor, DevicePosture, DeviceResult, EncodedScreenshot, FoldRequest,
    Keystroke, Point, PostureState, Rect, ScreenshotRequest, TouchPhase, UiElement,
};
use tether_core::orientation::DeviceOrientation;
use tether_core::prompts::fake::FakePromptHost;
use tether_core::prompts::{Prompt, PromptAnswer, PromptButton, PromptHost, PromptResult};
use tether_core::settings::{
    DeviceSetting, DeviceSettingsState, DeviceSettingsSupport, GeoLocation,
};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession, sample_settings};
use tether_core::tools::{ToolFailure, ToolOutput};
use tether_core::user_defaults::{DomainContents, DomainKind};
use tokio::time::sleep;

const DEVICE: &str = "FAKE-IPHONE";
const TAKEN: &str = "Fake iPhone is in use by Someone.";
const SECRET: &str = "PersonSecret";

/// A holder a test takes the device from by setting `taken`, counting how often it is asked.
#[derive(Default)]
struct Holder {
    taken: AtomicBool,
    asked: AtomicUsize,
}

impl Holder {
    fn take(&self) {
        self.taken.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl DeviceHolds for Holder {
    async fn agent_call(&self, id: &str) -> Result<(), String> {
        assert_eq!(id, DEVICE);
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.taken.load(Ordering::SeqCst) {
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

fn screen(nodes: Vec<UiElement>) -> UiElement {
    UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(nodes)
}

fn button(label: &str, y: f64) -> UiElement {
    UiElement::new("Button", Rect::new(25., y, 150., 40.)).label(label)
}

fn text_field(label: &str, y: f64) -> UiElement {
    UiElement::new("TextField", Rect::new(25., y, 300., 40.)).label(label)
}

/// Two controls that both match `label:"Wanted"`; one carries the person's private value.
fn ambiguous() -> Vec<UiElement> {
    vec![
        button("Wanted", 400.),
        UiElement::new("Button", Rect::new(25., 520., 150., 40.))
            .label("Wanted")
            .value(SECRET),
    ]
}

fn touches(phone: &FakeSession) -> usize {
    phone
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

/// The reply's whole text, whether it came back as a result or as a failure.
fn text_of(reply: &Result<ToolOutput, ToolFailure>) -> String {
    match reply {
        Ok(output) => output.joined_text(),
        Err(failure) => failure.to_string(),
    }
}

/// A reply that is the holder's refusal or a withheld result: an error, with the holder's
/// sentence, and nothing of the person's screen.
fn refused(reply: &Result<ToolOutput, ToolFailure>) -> String {
    let text = text_of(reply);
    match reply {
        Ok(output) => assert!(output.is_error, "{text}"),
        Err(ToolFailure::Failed(_)) => {}
        Err(other) => panic!("expected a refusal, got {other:?}"),
    }
    assert!(text.contains(TAKEN), "{text}");
    assert!(!text.contains(SECRET), "{text}");
    text
}

/// The fake phone with a slow first read: the next tree read or screenshot after `first` is set
/// takes two seconds, and typing takes two seconds while `typing` is set. Every text-size
/// change is recorded with whether the device was taken at the time.
struct Slow {
    phone: Arc<FakeSession>,
    holder: Arc<Holder>,
    first: AtomicBool,
    typing: AtomicBool,
    fail_press: AtomicBool,
    delay_confirmation: AtomicBool,
    switches: std::sync::Mutex<Vec<(DeviceSetting, bool)>>,
}

impl Slow {
    async fn wait_if_first(&self) {
        if self.first.swap(false, Ordering::SeqCst) {
            sleep(Duration::from_secs(2)).await;
        }
    }

    async fn delay_after_change(&self) {
        if self.delay_confirmation.load(Ordering::SeqCst) {
            sleep(Duration::from_secs(2)).await;
        }
    }

    fn switches(&self) -> Vec<(DeviceSetting, bool)> {
        self.switches.lock().unwrap().clone()
    }
}

#[async_trait]
impl DeviceSession for Slow {
    fn device(&self) -> DeviceDescriptor {
        self.phone.device()
    }

    fn capabilities(&self) -> Capabilities {
        self.phone.capabilities()
    }

    async fn ui_tree(&self) -> DeviceResult<UiElement> {
        self.wait_if_first().await;
        self.phone.ui_tree().await
    }

    async fn screenshot(&self, request: ScreenshotRequest) -> DeviceResult<EncodedScreenshot> {
        self.wait_if_first().await;
        self.phone.screenshot(request).await
    }

    async fn send_touch(&self, phase: TouchPhase, point: Point) -> DeviceResult<()> {
        self.phone.send_touch(phase, point).await
    }

    async fn type_text(&self, text: &str) -> DeviceResult<()> {
        if self.typing.load(Ordering::SeqCst) {
            sleep(Duration::from_secs(2)).await;
        }
        self.phone.type_text(text).await
    }

    async fn press(&self, keystroke: Keystroke) -> DeviceResult<()> {
        if self.delay_confirmation.load(Ordering::SeqCst)
            && self
                .phone
                .events()
                .iter()
                .any(|event| matches!(event, FakeEvent::Key(..)))
        {
            sleep(Duration::from_secs(2)).await;
            return Err(tether_core::model::DeviceError::OperationFailed(
                SECRET.into(),
            ));
        }
        if self.fail_press.load(Ordering::SeqCst) {
            return Err(tether_core::model::DeviceError::OperationFailed(
                "the key could not be pressed".into(),
            ));
        }
        self.phone.press(keystroke).await
    }

    async fn current_orientation(&self) -> DeviceResult<DeviceOrientation> {
        self.wait_if_first().await;
        self.phone.current_orientation().await
    }

    async fn rotate_to(&self, orientation: DeviceOrientation) -> DeviceResult<()> {
        self.phone.rotate_to(orientation).await?;
        if self.delay_confirmation.load(Ordering::SeqCst) {
            self.first.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn posture_state(&self) -> DeviceResult<PostureState> {
        self.wait_if_first().await;
        self.phone.posture_state().await
    }

    async fn fold(&self, request: FoldRequest) -> DeviceResult<()> {
        self.phone.fold(request).await?;
        if self.delay_confirmation.load(Ordering::SeqCst) {
            self.first.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        self.phone.settings().await
    }

    async fn settings_support(&self) -> DeviceSettingsSupport {
        self.wait_if_first().await;
        self.phone.settings_support().await
    }

    async fn set_simulated_location(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        self.phone.set_simulated_location(location).await?;
        self.delay_after_change().await;
        Ok(())
    }

    async fn locale(&self) -> DeviceResult<DeviceLocale> {
        self.wait_if_first().await;
        self.phone.locale().await
    }

    async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        let changed = self.phone.set_locale(locale).await?;
        self.delay_after_change().await;
        Ok(changed)
    }

    async fn user_defaults(
        &self,
        app: &str,
        domain: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        self.wait_if_first().await;
        self.phone.user_defaults(app, domain).await
    }

    async fn set_user_default(
        &self,
        app: &str,
        domain: Option<&str>,
        key: &str,
        value: &Value,
    ) -> DeviceResult<()> {
        self.phone.set_user_default(app, domain, key, value).await?;
        self.delay_after_change().await;
        Ok(())
    }

    async fn remove_user_default(
        &self,
        app: &str,
        domain: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        let existed = self.phone.remove_user_default(app, domain, key).await?;
        self.delay_after_change().await;
        Ok(existed)
    }

    async fn apply_setting(&self, setting: DeviceSetting) -> DeviceResult<()> {
        let taken = self.holder.taken.load(Ordering::SeqCst);
        self.switches.lock().unwrap().push((setting, taken));
        self.phone.apply_setting(setting).await?;
        self.delay_after_change().await;
        Ok(())
    }
}

struct SlowBackend(Arc<Slow>);

#[async_trait]
impl DeviceBackend for SlowBackend {
    async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
        Ok(vec![self.0.device()])
    }

    async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        assert_eq!(id, DEVICE);
        Ok(self.0.clone())
    }
}

/// A prompt host whose next read takes two seconds once `first` is set.
#[derive(Default)]
struct SlowPrompts {
    inner: FakePromptHost,
    first: AtomicBool,
}

#[async_trait]
impl PromptHost for SlowPrompts {
    async fn current(&self, device_id: &str) -> PromptResult<Option<Prompt>> {
        if self.first.swap(false, Ordering::SeqCst) {
            sleep(Duration::from_secs(2)).await;
        }
        self.inner.current(device_id).await
    }

    async fn answer(&self, device_id: &str, choice: &str) -> PromptResult<PromptAnswer> {
        self.inner.answer(device_id, choice).await
    }
}

fn persons_prompt() -> Prompt {
    Prompt {
        kind: "alert".into(),
        permission: None,
        app: Some("Notes".into()),
        title: Some(format!("Delete {SECRET}?")),
        message: None,
        buttons: vec![
            PromptButton {
                label: "Delete".into(),
                role: "default".into(),
                enabled: true,
            },
            PromptButton {
                label: "Cancel".into(),
                role: "cancel".into(),
                enabled: true,
            },
        ],
        needs_person: false,
    }
}

struct Agent {
    h: Harness,
    holder: Arc<Holder>,
    phone: Arc<FakeSession>,
    slow: Option<Arc<Slow>>,
    prompts: Arc<SlowPrompts>,
}

impl Agent {
    fn new() -> Self {
        Self::build(false)
    }

    /// An agent on [`Slow`], with nothing slowed yet.
    fn slow() -> Self {
        Self::build(true)
    }

    fn build(slow: bool) -> Self {
        let holder = Arc::new(Holder::default());
        let prompts = Arc::new(SlowPrompts::default());
        let slow = slow.then(|| {
            let phone = FakeBackend::new().fake_session(DEVICE).unwrap();
            phone.set_settings(sample_settings());
            Arc::new(Slow {
                phone,
                holder: holder.clone(),
                first: AtomicBool::new(false),
                typing: AtomicBool::new(false),
                fail_press: AtomicBool::new(false),
                delay_confirmation: AtomicBool::new(false),
                switches: Default::default(),
            })
        });
        let holds: Arc<dyn DeviceHolds> = holder.clone();
        let prompt_host: Arc<dyn PromptHost> = prompts.clone();
        let backend = slow.clone();
        let h = Harness::with(vec![], move |host| {
            host.holds = Some(holds);
            host.prompts = Some(prompt_host);
            if let Some(slow) = backend {
                host.registry = DeviceRegistry::new(vec![Arc::new(SlowBackend(slow))]);
            }
        });
        h.session.keep_to_device_holds();
        let phone = slow.as_ref().map_or_else(|| h.phone(), |s| s.phone.clone());
        phone.set_ui_tree(screen(vec![
            button("One", 200.),
            button("Two", 260.),
            button("Three", 320.),
        ]));
        Self {
            h,
            holder,
            phone,
            slow,
            prompts,
        }
    }

    fn phone(&self) -> Arc<FakeSession> {
        self.phone.clone()
    }

    fn slowed(&self) -> &Slow {
        self.slow.as_deref().expect("an agent on the slow phone")
    }

    async fn call(&self, tool: &str, mut args: Value) -> Result<ToolOutput, ToolFailure> {
        args["device"] = json!(DEVICE);
        self.h.call(tool, args).await
    }

    /// Runs `tool` while the person takes the device after `at` (or not, with `take` false) and
    /// `then` changes their screen.
    async fn during(
        &self,
        tool: &str,
        args: Value,
        take: bool,
        at: Duration,
        then: impl AsyncFnOnce(),
    ) -> Result<ToolOutput, ToolFailure> {
        let person = async {
            sleep(at).await;
            if take {
                self.holder.take();
            }
            then().await;
        };
        let (reply, ()) = tokio::join!(self.call(tool, args), person);
        reply
    }
}

// MARK: F1-86-3: the holder's refusal is a fact of the call, not a phrase in its message

/// A fill whose first field gets the words of a refusal, and whose second field turns ambiguous
/// on the person's screen after the takeover, in a batch or a run of commands.
async fn fill_that_types_the_refusal_phrase(path: &str, take: bool) -> (Agent, String) {
    let a = Agent::new();
    let typed = "the device is no longer the agents'";
    a.phone()
        .set_ui_tree(screen(vec![text_field("Name", 300.)]));
    let fill = json!({"fields":[{"label":"Name","text":typed},{"label":"Wanted","text":"x"}]});
    let args = match path {
        "batch" => json!({"steps":[{"tool":"fill","arguments":fill}]}),
        _ => json!({"commands":format!("fill \"Name\" \"{typed}\"\nfill \"Wanted\" \"x\"")}),
    };
    let person = async {
        sleep(Duration::from_millis(1000)).await;
        if take {
            a.holder.take();
        }
        sleep(Duration::from_millis(600)).await;
        let mut nodes = vec![text_field("Name", 300.)];
        nodes.extend(ambiguous());
        a.phone().set_ui_tree(screen(nodes));
    };
    let (reply, ()) = tokio::join!(a.call(path, args), person);
    let text = text_of(&reply);
    if take {
        refused(&reply);
    }
    (a, text)
}

#[tokio::test(start_paused = true)]
async fn typed_text_that_reads_like_a_refusal_does_not_let_a_late_failure_through() {
    for path in ["batch", "run_steps"] {
        let (a, text) = fill_that_types_the_refusal_phrase(path, true).await;
        assert!(!text.contains("matches 2"), "{path}: {text}");
        assert_eq!(touches(&a.phone()), 1, "{path}: only the first field");
    }
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_holder_still_gets_the_failure_of_a_fill_that_typed_the_phrase() {
    for path in ["batch", "run_steps"] {
        let (a, text) = fill_that_types_the_refusal_phrase(path, false).await;
        assert!(text.contains("matches 2"), "{path}: {text}");
        assert_eq!(touches(&a.phone()), 1, "{path}");
    }
}

// MARK: F1-86-1: a single call that took a second or more asks the holder before it answers

/// A target that turns up ambiguous on the person's screen 1.6 s into the call, after the
/// takeover at 250 ms: the failure would list the person's controls with their values.
#[tokio::test(start_paused = true)]
async fn an_ambiguous_target_after_takeover_does_not_list_the_persons_controls() {
    for take in [true, false] {
        for (tool, args) in [
            ("tap", json!({"label":"Wanted"})),
            ("double_tap", json!({"label":"Wanted"})),
            ("long_press", json!({"label":"Wanted"})),
            (
                "fill",
                json!({"fields":[{"label":"Wanted","text":"agent text"}]}),
            ),
        ] {
            let a = Agent::new();
            let reply = a
                .during(tool, args, take, Duration::from_millis(250), async || {
                    sleep(Duration::from_millis(1350)).await;
                    a.phone().set_ui_tree(screen(ambiguous()));
                })
                .await;
            assert_eq!(touches(&a.phone()), 0, "{tool}: {reply:?}");
            let text = text_of(&reply);
            if take {
                refused(&reply);
                assert!(!text.contains("matches 2"), "{tool}: {text}");
            } else {
                assert!(text.contains("matches 2"), "{tool}: {text}");
            }
        }
    }
}

/// A target that never turns up: whether it did is how the call's wait ended.
#[tokio::test(start_paused = true)]
async fn a_target_that_never_appears_after_takeover_does_not_say_so() {
    for take in [true, false] {
        let a = Agent::new();
        let reply = a
            .during(
                "tap",
                json!({"label":"Wanted"}),
                take,
                Duration::from_millis(250),
                async || a.phone().set_ui_tree(screen(vec![button(SECRET, 400.)])),
            )
            .await;
        assert_eq!(touches(&a.phone()), 0);
        let text = text_of(&reply);
        assert_eq!(text.contains("No element"), !take, "{text}");
        if take {
            refused(&reply);
        }
    }
}

/// Typing that takes two seconds, with the person's field holding a private value afterwards:
/// type_text reads the screen after typing to say where the text went.
#[tokio::test(start_paused = true)]
async fn type_text_does_not_report_the_persons_field_after_takeover() {
    let field = |value: &str| screen(vec![text_field("Name", 400.).value(value)]);
    for take in [true, false] {
        let a = Agent::slow();
        a.slowed().typing.store(true, Ordering::SeqCst);
        a.phone().set_ui_tree(field(""));
        let reply = a
            .during(
                "type_text",
                json!({"text":"abc"}),
                take,
                Duration::from_millis(200),
                async || a.phone().set_ui_tree(field(SECRET)),
            )
            .await;
        let text = text_of(&reply);
        if take {
            refused(&reply);
            assert!(text.starts_with("Sent text input."), "{text}");
        } else {
            assert!(
                text.contains("now holds") && text.contains(SECRET),
                "{text}"
            );
        }
    }
}

/// A plain audit whose read of the screen takes two seconds, with a takeover at 200 ms.
#[tokio::test(start_paused = true)]
async fn a_slow_plain_audit_is_withheld_after_takeover() {
    for (take, format) in [
        (true, json!({})),
        (true, json!({"format":"json"})),
        (false, json!({})),
    ] {
        let a = Agent::slow();
        a.slowed().first.store(true, Ordering::SeqCst);
        let reply = a
            .during(
                "accessibility_audit",
                format.clone(),
                take,
                Duration::from_millis(200),
                async || {
                    a.phone().set_ui_tree(screen(vec![
                        UiElement::new("Button", Rect::new(25., 460., 20., 20.)).label(SECRET),
                    ]))
                },
            )
            .await;
        let text = text_of(&reply);
        if !take {
            assert!(text.contains(SECRET), "{text}");
            continue;
        }
        refused(&reply);
        if format["format"] == "json" {
            let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
            assert!(value["screen_withheld"].is_string(), "{text}");
        } else {
            assert!(text.starts_with("The screen is not shown"), "{text}");
        }
    }
}

/// A read with no check of its own: an alert whose read takes two seconds.
#[tokio::test(start_paused = true)]
async fn a_slow_alert_read_is_withheld_after_takeover() {
    for take in [true, false] {
        let a = Agent::new();
        a.prompts.inner.show(DEVICE, persons_prompt());
        a.prompts.first.store(true, Ordering::SeqCst);
        let reply = a
            .during(
                "get_alert",
                json!({}),
                take,
                Duration::from_millis(200),
                async || {},
            )
            .await;
        let text = text_of(&reply);
        if take {
            refused(&reply);
        } else {
            assert!(text.contains(SECRET), "{text}");
        }
    }
}

/// A call that took a second or more is asked about once more, and only then, when the holder
/// keeps the device.
#[tokio::test(start_paused = true)]
async fn only_a_slow_single_call_asks_the_holder_once_more() {
    let a = Agent::new();
    a.prompts.inner.show(DEVICE, persons_prompt());
    let asked = || a.holder.asked.load(Ordering::SeqCst);
    a.call("get_alert", json!({})).await.unwrap();
    let quick = asked();
    a.prompts.first.store(true, Ordering::SeqCst);
    let text = a.call("get_alert", json!({})).await.unwrap().joined_text();
    assert!(text.contains(SECRET), "{text}");
    assert_eq!(asked() - quick, quick + 1, "one more ask for the slow read");
}

// MARK: F1-86-2: a read that decides an input is followed by an ask, then the input

/// A largest-text audit whose first read takes two seconds, with a takeover at 200 ms: the
/// person's text size must not change, and nothing the audit read goes back.
#[tokio::test(start_paused = true)]
async fn a_large_text_audit_leaves_the_text_size_alone_after_takeover() {
    for take in [true, false] {
        for contrast in [false, true] {
            let a = Agent::slow();
            let before = a.phone().settings_now().content_size;
            a.slowed().first.store(true, Ordering::SeqCst);
            let reply = a
                .during(
                    "accessibility_audit",
                    json!({"largest_text":true,"contrast":contrast}),
                    take,
                    Duration::from_millis(200),
                    async || {
                        a.phone().set_ui_tree(screen(vec![
                            UiElement::new("Button", Rect::new(25., 460., 20., 20.)).label(SECRET),
                        ]))
                    },
                )
                .await;
            let switches = a.slowed().switches();
            assert_eq!(a.phone().settings_now().content_size, before);
            if take {
                assert!(switches.is_empty(), "{switches:?}");
                let text = refused(&reply);
                assert!(!text.contains("Accessibility audit"), "{text}");
            } else {
                assert_eq!(
                    switches.len(),
                    2,
                    "to the largest size and back: {switches:?}"
                );
                assert!(switches.iter().all(|(_, taken)| !taken));
                assert!(text_of(&reply).contains("Accessibility audit"));
            }
        }
    }
}

/// With no size change the first read is the whole audit. There was no holder check
/// before a switch to confirm the screen still belonged to the caller.
#[tokio::test(start_paused = true)]
async fn a_large_text_audit_with_no_switch_needs_a_current_screen() {
    for size in [Some(tether_core::accessibility::LARGEST_TEXT), None] {
        for format in ["text", "json"] {
            for batch in [false, true] {
                for take in [false, true] {
                    let a = Agent::slow();
                    let mut settings = sample_settings();
                    settings.content_size = size;
                    a.phone().set_settings(settings);
                    a.slowed().first.store(true, Ordering::SeqCst);
                    let args = json!({"largest_text":true, "contrast":false,"format":format});
                    let (name, request) = if batch {
                        (
                            "batch",
                            json!({"steps":[{"tool":"accessibility_audit","arguments":args}]}),
                        )
                    } else {
                        ("accessibility_audit", args)
                    };
                    let reply = a
                        .during(
                            name,
                            request,
                            take,
                            Duration::from_millis(200),
                            async || {
                                a.phone().set_ui_tree(screen(vec![
                                    UiElement::new("Button", Rect::new(25., 460., 20., 20.))
                                        .label(SECRET),
                                ]));
                            },
                        )
                        .await;
                    assert!(a.slowed().switches().is_empty());
                    assert_eq!(a.phone().settings_now().content_size, size);
                    let all = text_of(&reply);
                    if !take {
                        assert!(reply.is_ok_and(|o| !o.is_error), "{all}");
                        assert!(all.contains(SECRET), "{all}");
                        continue;
                    }
                    refused(&reply);
                    let why = format!(
                        "The screen is not shown: the device is no longer the agents' to use. {TAKEN}"
                    );
                    if format == "json" {
                        let value: Value =
                            serde_json::from_str(&all).unwrap_or_else(|_| panic!("{all}"));
                        let mut expected = json!({"screen_withheld":why});
                        if batch {
                            expected["stopped"] =
                                json!("Stopped at step 1 of 1 (accessibility_audit).");
                        }
                        assert_eq!(value, expected);
                    } else if batch {
                        assert_eq!(
                            all,
                            format!("Stopped at step 1 of 1 (accessibility_audit).\n{why}")
                        );
                    } else {
                        assert_eq!(all, why);
                    }
                }
            }
        }
    }
}

fn keyboard(action: &str) -> Vec<UiElement> {
    let key = |label: &str, identifier: &str, frame: Rect| {
        UiElement::new("Button", frame)
            .label(label)
            .identifier(identifier)
    };
    let mut keys: Vec<UiElement> = "qwertyuiopasdfghjklzxcvbnm"
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let frame = Rect::new(
                4.0 + 39.0 * (i % 10) as f64,
                590.0 + 54.0 * (i / 10) as f64,
                39.0,
                54.0,
            );
            UiElement::new("Button", frame).label(c.to_string())
        })
        .collect();
    keys.push(key("delete", "delete", Rect::new(348., 698., 51., 54.)));
    keys.push(key("", "space", Rect::new(103., 752., 187., 54.)));
    keys.push(key(action, action, Rect::new(330., 752., 69., 54.)));
    keys
}

/// go_back, the keyboard's action key and hide_keyboard read the screen to find what to tap:
/// with that read taking two seconds and a takeover at 200 ms, nothing is tapped.
#[tokio::test(start_paused = true)]
async fn a_slow_read_before_a_navigation_tap_sends_no_touch_after_takeover() {
    let back = screen(vec![
        UiElement::new("Button", Rect::new(16., 62., 44., 44.))
            .label("Settings")
            .identifier("BackButton"),
    ]);
    let mut done = keyboard("return");
    done.push(
        UiElement::new("Button", Rect::new(330., 545., 60., 40.))
            .label("Done")
            .identifier("Done"),
    );
    for take in [true, false] {
        for (tool, args, tree) in [
            ("go_back", json!({}), back.clone()),
            (
                "press_key",
                json!({"key":"ime_action"}),
                screen(keyboard("Search")),
            ),
            ("hide_keyboard", json!({}), screen(done.clone())),
        ] {
            let a = Agent::slow();
            a.phone().set_ui_tree(tree);
            a.slowed().first.store(true, Ordering::SeqCst);
            let reply = a
                .during(tool, args, take, Duration::from_millis(200), async || {})
                .await;
            if take {
                assert_eq!(touches(&a.phone()), 0, "{tool}: {reply:?}");
                let message = refused(&reply);
                assert!(
                    !message.contains("Pressed") && !message.contains("Tapped"),
                    "{message}"
                );
                assert!(!message.contains("\"action\""), "{message}");
            } else {
                assert_eq!(touches(&a.phone()), 1, "{tool}: {reply:?}");
                assert!(
                    reply.as_ref().is_ok_and(|o| !o.is_error),
                    "{tool}: {reply:?}"
                );
            }
        }
    }
}

/// handle_alert reads the prompt, then answers it: with the read taking two seconds and a
/// takeover at 200 ms, no answer reaches the host.
#[tokio::test(start_paused = true)]
async fn a_slow_alert_read_gets_no_answer_after_takeover() {
    for take in [true, false] {
        let a = Agent::new();
        a.prompts.inner.show(DEVICE, persons_prompt());
        a.prompts.first.store(true, Ordering::SeqCst);
        let reply = a
            .during(
                "handle_alert",
                json!({"action":"dismiss"}),
                take,
                Duration::from_millis(200),
                async || {},
            )
            .await;
        let answers = a.prompts.inner.answers();
        if take {
            assert!(answers.is_empty(), "{answers:?}");
            refused(&reply);
        } else {
            assert_eq!(answers.len(), 1, "{reply:?}");
        }
    }
}

// MARK: F1-86-4: an edit keeps what it sent when a later part ends it

/// A fill whose second field never appears, with a takeover at 600 ms, after the first field got
/// its text: the call says it sent input to field 1, and nothing of how the wait ended.
#[tokio::test(start_paused = true)]
async fn a_fill_ended_by_a_later_field_keeps_its_receipt_after_takeover() {
    let fill = json!({"fields":[{"label":"Name","text":"abc"},{"label":"Missing","text":"x"}]});
    for take in [true, false] {
        for path in ["fill", "batch"] {
            let a = Agent::new();
            a.phone()
                .set_ui_tree(screen(vec![text_field("Name", 300.)]));
            let args = match path {
                "batch" => json!({"steps":[{"tool":"fill","arguments":fill.clone()}]}),
                _ => fill.clone(),
            };
            let reply = a
                .during(path, args, take, Duration::from_millis(600), async || {})
                .await;
            assert_eq!(touches(&a.phone()), 1, "{path}: {reply:?}");
            let text = text_of(&reply);
            if take {
                refused(&reply);
                assert!(
                    text.contains("Sent input to field 1 of 2."),
                    "{path}: {text}"
                );
                assert!(!text.contains("No element"), "{path}: {text}");
                assert!(!text.contains("Filled"), "{path}: {text}");
            } else {
                assert!(text.contains("Could not fill field 2"), "{path}: {text}");
                assert!(text.contains("Filled before it"), "{path}: {text}");
            }
        }
    }
}

/// A fill and a type_text with `submit` whose Return press fails: an unchanged holder hears what
/// was typed as well as the failure; after a takeover during the two seconds of typing, the
/// receipt still says the input was sent, and no Return. The takeover comes at one second,
/// during the typing, after the field was tapped.
#[tokio::test(start_paused = true)]
async fn an_edit_whose_return_press_fails_keeps_what_it_typed() {
    for take in [true, false] {
        for (tool, args) in [
            (
                "fill",
                json!({"fields":[{"label":"Name","text":"abc"}],"submit":true}),
            ),
            ("type_text", json!({"text":"abc","submit":true})),
        ] {
            let a = Agent::slow();
            a.phone()
                .set_ui_tree(screen(vec![text_field("Name", 300.)]));
            a.slowed().typing.store(true, Ordering::SeqCst);
            a.slowed().fail_press.store(true, Ordering::SeqCst);
            let reply = a
                .during(tool, args, take, Duration::from_millis(1000), async || {})
                .await;
            let text = text_of(&reply);
            if take {
                refused(&reply);
                let sent = match tool {
                    "fill" => "Sent input to the requested fields.",
                    _ => "Sent text input.",
                };
                assert!(text.starts_with(sent), "{tool}: {text}");
                assert!(!text.contains("Return"), "{tool}: {text}");
            } else {
                assert!(
                    matches!(reply, Err(ToolFailure::Failed(_))),
                    "{tool}: {reply:?}"
                );
                assert!(
                    text.contains("Return could not be pressed"),
                    "{tool}: {text}"
                );
                let typed = match tool {
                    "fill" => "Filled \"Name\" with \"abc\".",
                    _ => "\"abc\"",
                };
                assert!(text.contains(typed), "{tool}: {text}");
            }
        }
    }
}

/// A fill names every field as it found it on the screen, with its role when the label does not
/// say it ("Email address" for a request that said "Email").
#[tokio::test(start_paused = true)]
async fn a_fill_names_the_fields_it_found() {
    let a = Agent::new();
    a.phone().set_ui_tree(screen(vec![
        text_field("Name", 300.),
        text_field("Email address", 360.),
    ]));
    let reply = a
        .call(
            "fill",
            json!({"fields":[{"label":"Name","text":"a"},{"label":"Email","text":"b"}]}),
        )
        .await;
    assert_eq!(
        text_of(&reply),
        "Filled \"Name\" with \"a\".\nFilled \"Email address\" with \"b\"."
    );
}

#[tokio::test(start_paused = true)]
async fn a_late_batch_result_keeps_only_the_navigation_input() {
    let back = screen(vec![
        UiElement::new("Button", Rect::new(16., 62., 44., 44.))
            .label("Settings")
            .identifier("BackButton"),
    ]);
    let mut done = keyboard("return");
    done.push(
        UiElement::new("Button", Rect::new(330., 545., 60., 40.))
            .label("Done")
            .identifier("Done"),
    );
    for (tool, args, tree, action) in [
        (
            "press_key",
            json!({"key":"ime_action"}),
            screen(keyboard("Search")),
            "Pressed the keyboard action.",
        ),
        (
            "go_back",
            json!({}),
            back,
            "Tapped the navigation bar's back button.",
        ),
        (
            "hide_keyboard",
            json!({}),
            screen(done),
            "Tapped a keyboard dismissal key.",
        ),
    ] {
        for batch in [false, true] {
            let a = Agent::slow();
            a.phone().set_ui_tree(tree.clone());
            let mut step = args.clone();
            step["wait_for"] = json!({"label":"Wanted","timeout_ms":3000});
            step["format"] = json!("json");
            let (name, request) = if batch {
                ("batch", json!({"steps":[{"tool":tool,"arguments":step}]}))
            } else {
                (tool, step)
            };
            let reply = a
                .during(
                    name,
                    request,
                    true,
                    Duration::from_millis(900),
                    async || {
                        assert_eq!(touches(&a.phone()), 1, "{tool}");
                        a.phone().set_ui_tree(screen(vec![button(SECRET, 400.)]));
                    },
                )
                .await;
            let all = refused(&reply);
            let value: Value = serde_json::from_str(&all).unwrap_or_else(|_| panic!("{all}"));
            assert_eq!(value["action"], action, "{tool}: {all}");
            assert!(value["outcome_withheld"].is_string(), "{all}");
            assert_eq!(value.get("stopped").is_some(), batch);
            assert_eq!(touches(&a.phone()), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_batch_result_with_no_keyboard_input_has_no_receipt() {
    let a = Agent::slow();
    let reply = a
        .during(
            "hide_keyboard",
            json!({"wait_for":{"label":"Wanted","timeout_ms":3000}}),
            true,
            Duration::from_millis(900),
            async || {},
        )
        .await;
    let all = refused(&reply);
    let value: Value = serde_json::from_str(&all).unwrap();
    assert!(value["outcome_withheld"].is_string(), "{all}");
    assert!(value.get("action").is_none(), "{all}");
    assert_eq!(touches(&a.phone()), 0);
}

fn foldable_agent() -> Agent {
    let a = Agent::slow();
    a.phone().set_posture_state(PostureState {
        posture: DevicePosture::Closed,
        settable: vec![DevicePosture::Closed, DevicePosture::Open],
        unsupported_reason: None,
        display: None,
        hinge_angle: Some(0.0),
        angle_settable: true,
    });
    a
}

fn movement_count(a: &Agent) -> usize {
    a.phone()
        .events()
        .iter()
        .filter(|event| matches!(event, FakeEvent::Rotate(_) | FakeEvent::Fold(_)))
        .count()
}

fn movement_request(tool: &str, args: Value, batch: bool) -> (&str, Value) {
    if batch {
        ("batch", json!({"steps":[{"tool":tool,"arguments":args}]}))
    } else {
        (tool, args)
    }
}

/// An orientation or posture read can outlast the agent's turn. There is no input to
/// report if the person takes control during that first read.
#[tokio::test(start_paused = true)]
async fn a_delayed_orientation_or_posture_read_precedes_the_first_input() {
    for (tool, args) in [
        ("rotate", json!({"orientation":"left"})),
        (
            "set_device_setting",
            json!({"setting":"hinge_angle","value":80}),
        ),
        ("rotate", json!({"orientation":"right","timeout_ms":3500})),
        (
            "fold_timeline",
            json!({"keyframes":[{"at_ms":0,"angle":30},{"at_ms":100,"angle":80}]}),
        ),
    ] {
        for batch in [false, true] {
            for take in [false, true] {
                let a = foldable_agent();
                a.slowed().first.store(true, Ordering::SeqCst);
                let (name, request) = movement_request(tool, args.clone(), batch);
                let reply = a
                    .during(
                        name,
                        request,
                        take,
                        Duration::from_millis(500),
                        async || {
                            assert_eq!(movement_count(&a), 0);
                        },
                    )
                    .await;
                if take {
                    assert_eq!(movement_count(&a), 0, "{tool} {batch}: {reply:?}");
                    let all = refused(&reply);
                    assert!(
                        !all.contains("Sent a") && !all.contains("\"action\""),
                        "{all}"
                    );
                } else {
                    assert!(
                        reply.as_ref().is_ok_and(|v| !v.is_error),
                        "{tool} {batch}: {reply:?}"
                    );
                    assert_eq!(
                        movement_count(&a),
                        if tool == "fold_timeline" { 2 } else { 1 }
                    );
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_delayed_rotation_keeps_the_request_without_orientation_or_timeout() {
    for timeout in [None, Some(1500), Some(3000)] {
        for batch in [false, true] {
            let a = Agent::slow();
            a.slowed().delay_confirmation.store(true, Ordering::SeqCst);
            let mut args = json!({"orientation":"left"});
            if let Some(ms) = timeout {
                args["timeout_ms"] = json!(ms);
            }
            let (name, request) = movement_request("rotate", args, batch);
            let reply = a
                .during(
                    name,
                    request,
                    true,
                    Duration::from_millis(500),
                    async || {
                        assert_eq!(movement_count(&a), 1);
                    },
                )
                .await;
            let all = refused(&reply);
            assert_eq!(movement_count(&a), 1);
            let action = "Sent a rotation request.";
            let reason = format!(
                "How it ended is not shown: the device is no longer the agents' to use. {TAKEN}"
            );
            if timeout.is_some() {
                let value: Value = serde_json::from_str(&all).unwrap_or_else(|_| panic!("{all}"));
                let mut expected = json!({"action":action,"outcome_withheld":reason});
                if batch {
                    expected["stopped"] = json!("Stopped at step 1 of 1 (rotate).");
                }
                assert_eq!(value, expected);
            } else {
                let prefix = if batch {
                    "Stopped at step 1 of 1 (rotate): "
                } else {
                    ""
                };
                assert_eq!(all, format!("{prefix}{action}\n{reason}"));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_rotation_already_at_its_target_has_no_receipt_when_withheld() {
    let a = Agent::slow();
    a.slowed().first.store(true, Ordering::SeqCst);
    let reply = a
        .during(
            "rotate",
            json!({"orientation":"portrait","timeout_ms":3500}),
            true,
            Duration::from_millis(500),
            async || {},
        )
        .await;
    let all = refused(&reply);
    assert_eq!(movement_count(&a), 0);
    let value: Value = serde_json::from_str(&all).unwrap_or_else(|_| panic!("{all}"));
    assert!(
        value.get("action").is_none() && value["outcome_withheld"].is_string(),
        "{all}"
    );
    assert!(!all.contains("portrait"), "{all}");
}

#[tokio::test(start_paused = true)]
async fn a_fold_keeps_only_the_angles_sent_before_takeover() {
    for batch in [false, true] {
        for between in [false, true] {
            let a = foldable_agent();
            a.slowed()
                .delay_confirmation
                .store(!between, Ordering::SeqCst);
            let second = if between { 1500 } else { 100 };
            let moves = if between { 1 } else { 2 };
            let args = json!({"keyframes":[{"at_ms":0,"angle":20},{"at_ms":second,"angle":160}]});
            let (name, request) = movement_request("fold_timeline", args, batch);
            let reply = a
                .during(
                    name,
                    request,
                    true,
                    Duration::from_millis(500),
                    async || {
                        assert_eq!(movement_count(&a), moves);
                    },
                )
                .await;
            let all = refused(&reply);
            assert_eq!(movement_count(&a), moves);
            let prefix = if batch {
                "Stopped at step 1 of 1 (fold_timeline): "
            } else {
                ""
            };
            let reason = format!(
                "How it ended is not shown: the device is no longer the agents' to use. {TAKEN}"
            );
            assert_eq!(
                all,
                format!("{prefix}Sent {moves} of 2 hinge angles.\n{reason}")
            );
        }
    }
}

/// Gestures of three seconds that Tether draws touch by touch, with a takeover at one second:
/// each stops on the next holder check, lifts its finger with a cancelled touch and says it was
/// stopped partway. An unchanged holder's gesture runs to its end.
#[tokio::test(start_paused = true)]
async fn a_long_gesture_stops_soon_after_takeover() {
    for (tool, args) in [
        (
            "swipe",
            json!({"from_x":200,"from_y":700,"to_x":200,"to_y":200,"duration_ms":3000}),
        ),
        (
            "drag",
            json!({"from_x":200,"from_y":700,"to_x":200,"to_y":200,"hold_ms":0,"duration_ms":3000}),
        ),
        ("long_press", json!({"label":"Two","duration_ms":3000})),
        (
            "drag",
            json!({"from":"One","to":"Two","hold_ms":2500,"duration_ms":500}),
        ),
        (
            "pinch",
            json!({"x":100,"y":200,"scale":1.5,"duration_ms":3000}),
        ),
    ] {
        for take in [true, false] {
            let a = Agent::new();
            let began = tokio::time::Instant::now();
            let reply = a
                .during(
                    tool,
                    args.clone(),
                    take,
                    Duration::from_millis(1000),
                    async || {},
                )
                .await;
            let took = began.elapsed();
            let last = a.phone().touches().last().map(|(phase, _)| *phase);
            let text = text_of(&reply);
            if take {
                refused(&reply);
                assert!(text.starts_with("Started "), "{tool}: {text}");
                assert!(text.contains("stopped partway"), "{tool}: {text}");
                assert_eq!(last, Some(TouchPhase::Cancelled), "{tool}");
                assert!(took < Duration::from_millis(1400), "{tool}: {took:?}");
            } else {
                assert!(reply.is_ok_and(|output| !output.is_error), "{tool}: {text}");
                assert_eq!(last, Some(TouchPhase::Ended), "{tool}");
                // Its steps round the 3 s down a little.
                assert!(took >= Duration::from_millis(2900), "{tool}: {took:?}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn takeover_lifts_every_finger_of_a_scripted_gesture() {
    for args in [
        json!({"kind":"pan","dx":15,"duration_ms":3000}),
        json!({"kind":"path","samples":[
            {"at_ms":0,"points":[{"x":60,"y":40},{"x":160,"y":40}]},
            {"at_ms":3000,"points":[{"x":60,"y":80},{"x":160,"y":80}]}
        ]}),
    ] {
        let a = Agent::new();
        let reply = a
            .during(
                "gesture",
                args,
                true,
                Duration::from_millis(400),
                async || {},
            )
            .await;
        let text = refused(&reply);
        assert!(text.contains("stopped partway"), "{text}");
        assert_eq!(a.phone().touches().last().unwrap().0, TouchPhase::Cancelled);
        assert!(
            matches!(a.phone().events().last(), Some(FakeEvent::ExtraTouch(t)) if t.phase == TouchPhase::Cancelled)
        );
    }
}

fn settings_agent() -> Agent {
    let a = Agent::slow();
    a.phone().set_locale_support(
        DeviceLocale::new("en", Some("US".into())),
        LocaleChange::default(),
    );
    a.phone().add_user_defaults(
        "com.example.Notes",
        "com.example.Notes",
        DomainKind::App,
        json!({"theme":SECRET}),
    );
    a
}

fn device_changes(a: &Agent) -> usize {
    a.phone()
        .events()
        .iter()
        .filter(|event| {
            matches!(
                event,
                FakeEvent::Setting(_)
                    | FakeEvent::Location(_)
                    | FakeEvent::LocaleSet(_)
                    | FakeEvent::UserDefaultSet(..)
                    | FakeEvent::UserDefaultRemoved(..)
            )
        })
        .count()
}

fn settings_cases() -> [(&'static str, Value, &'static str); 6] {
    [
        (
            "set_device_setting",
            json!({"setting":"reduce_motion","value":true}),
            "Sent the device setting.",
        ),
        (
            "set_location",
            json!({"latitude":1,"longitude":2}),
            "Sent the location request.",
        ),
        ("clear_location", json!({}), "Sent the location request."),
        (
            "set_device_language",
            json!({"language":"de"}),
            "Sent the language or region change.",
        ),
        (
            "set_user_default",
            json!({"bundle_id":"com.example.Notes","key":"theme","value":1}),
            "Saved the app preference.",
        ),
        (
            "delete_user_default",
            json!({"bundle_id":"com.example.Notes","key":"theme"}),
            "Deleted the app preference.",
        ),
    ]
}

#[tokio::test(start_paused = true)]
async fn a_change_after_a_slow_settings_read_needs_the_device_to_still_be_held() {
    for (tool, args, receipt) in settings_cases() {
        for batch in [false, true] {
            for take in [false, true] {
                let a = settings_agent();
                a.slowed().first.store(true, Ordering::SeqCst);
                let (name, request) = movement_request(tool, args.clone(), batch);
                let reply = a
                    .during(
                        name,
                        request,
                        take,
                        Duration::from_millis(500),
                        async || {
                            assert_eq!(device_changes(&a), 0, "{tool}");
                        },
                    )
                    .await;
                assert_eq!(device_changes(&a), usize::from(!take), "{tool}: {reply:?}");
                if take {
                    let text = refused(&reply);
                    assert!(
                        !text.contains(receipt) && !text.contains("withheld"),
                        "{tool}: {text}"
                    );
                } else {
                    assert!(
                        matches!(reply, Ok(ref output) if !output.is_error),
                        "{tool}: {reply:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_change_before_a_slow_confirmation_keeps_only_the_receipt() {
    for (tool, args, receipt) in settings_cases() {
        for batch in [false, true] {
            let a = settings_agent();
            a.slowed().delay_confirmation.store(true, Ordering::SeqCst);
            let (name, request) = movement_request(tool, args.clone(), batch);
            let reply = a
                .during(
                    name,
                    request,
                    true,
                    Duration::from_millis(500),
                    async || {
                        assert_eq!(device_changes(&a), 1, "{tool}");
                    },
                )
                .await;
            let text = refused(&reply);
            assert_eq!(text.matches(receipt).count(), 1, "{tool}: {text}");
            assert_eq!(device_changes(&a), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_unchanged_language_or_missing_preference_has_no_receipt() {
    for (tool, args) in [
        ("set_device_language", json!({"language":"en"})),
        (
            "delete_user_default",
            json!({"bundle_id":"com.example.Notes","key":"missing"}),
        ),
    ] {
        let a = settings_agent();
        a.slowed()
            .first
            .store(tool == "set_device_language", Ordering::SeqCst);
        a.slowed().delay_confirmation.store(true, Ordering::SeqCst);
        let reply = a
            .during(tool, args, true, Duration::from_millis(500), async || {})
            .await;
        let text = refused(&reply);
        assert!(text.starts_with("How it ended is not shown"), "{text}");
        assert_eq!(device_changes(&a), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn only_successful_keys_count_when_a_later_stroke_fails() {
    for batch in [false, true] {
        let a = Agent::slow();
        a.slowed().delay_confirmation.store(true, Ordering::SeqCst);
        let (tool, args) = movement_request("press_key", json!({"sequence":["x","y","z"]}), batch);
        let reply = a
            .during(tool, args, true, Duration::from_millis(500), async || {})
            .await;
        let text = refused(&reply);
        assert_eq!(text.matches("Pressed 1 key.").count(), 1, "{text}");
        assert_eq!(
            a.phone()
                .events()
                .iter()
                .filter(|e| matches!(e, FakeEvent::Key(..)))
                .count(),
            2
        );
    }
}
