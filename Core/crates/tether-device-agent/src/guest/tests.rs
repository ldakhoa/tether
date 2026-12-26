//! The steps of a hold through its real circuit agent and tool host, with a fake device and
//! fake device sessions.

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use tether_core::device::DeviceRegistry;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest, NoObserver};
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::testing::{
    FakeBackend, FakeEvent, FakeSession, SAMPLE_CRASH_REPORT, sample_devices, sample_logs,
    sample_reports, sample_settings,
};
use tether_core::tools::{HostPaths, Tool};
use tether_core::user_defaults::DomainKind;
use tether_hub_link::agent::{
    DeviceAgent, Request, SAVE_BASELINE, SAVE_BEGAN, SAVE_NAME_TAKEN, SAVE_NOT_OFFERED,
};
use tether_hub_link::watch::FrameSize;

use super::*;
use crate::host::{NetworkRequest, NetworkState, StartAnswer, VideoAnswer, VideoRequest};
use crate::ports::DevicePorts;
use crate::restore::HoldRestore;

pub(crate) const SIMULATOR: &str = "FAKE-IPHONE";
pub(crate) const EMULATOR: &str = "FAKE-PIXEL";
const APP: &str = "com.example.Notes";
const HOME: &str = "/Users/someone";

/// Answers every question the same way, or leaves it open, and keeps each one.
pub(crate) struct Asked(
    Option<ApprovalDecision>,
    pub(crate) Mutex<Vec<ApprovalRequest>>,
);

#[async_trait]
impl ApprovalProvider for Asked {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.1.lock().unwrap().push(request);
        match self.0 {
            Some(decision) => decision,
            None => std::future::pending().await,
        }
    }
}

/// The device sessions of a machine, as far as one hold of one device sees them.
pub(crate) struct Sessions {
    device: &'static str,
    single_use: bool,
    held: AtomicBool,
    /// What runs when the hold ends.
    pub(crate) restores: Mutex<Vec<HoldRestore>>,
    /// Whether the simulator is offline, on a machine that can cut its network.
    pub(crate) offline: Mutex<Option<bool>>,
    /// The sentence that refuses to save the device, or None to begin.
    pub(crate) refuses_save: Mutex<Option<String>>,
    /// The device, the version and the hub's id of each save that was asked for.
    pub(crate) saves: Mutex<Vec<[String; 3]>>,
}

#[async_trait]
impl AgentHost for Sessions {
    async fn access(&self, device: String, _: String, request: HoldRequest) -> HoldAnswer {
        assert_eq!(device, self.device);
        if request == HoldRequest::Claim {
            self.held.store(true, Ordering::SeqCst);
        }
        if self.held.load(Ordering::SeqCst) {
            HoldAnswer::Granted
        } else {
            HoldAnswer::Refused {
                message: "Not held.".into(),
            }
        }
    }
    async fn begin_start(&self, _: String, _: String) -> StartAnswer {
        StartAnswer::Refused {
            sentence: "No starts.".into(),
        }
    }
    async fn start_refusal(&self, _: String, _: String, _: bool) -> Option<String> {
        None
    }
    async fn end_start(&self, _: String, _: String) {}
    async fn release(&self, _: String, _: String) {
        self.held.store(false, Ordering::SeqCst);
    }
    fn single_use(&self) -> bool {
        self.single_use
    }
    async fn restore_after_hold(&self, _: String, _: String, restore: HoldRestore) -> bool {
        let held = self.held.load(Ordering::SeqCst);
        if held {
            self.restores.lock().unwrap().push(restore);
        }
        held
    }
    async fn flow_video(&self, _: String, _: String, _: VideoRequest) -> VideoAnswer {
        VideoAnswer::Unavailable
    }
    async fn simulator_network(
        &self,
        device: String,
        _: String,
        request: NetworkRequest,
    ) -> Option<NetworkState> {
        assert_eq!(device, self.device);
        let mut state = self.offline.lock().unwrap();
        let was_offline = (*state)?;
        let offline = match request {
            NetworkRequest::Check => was_offline,
            NetworkRequest::Offline => true,
            NetworkRequest::Online => false,
        };
        *state = Some(offline);
        Some(NetworkState {
            was_offline,
            offline,
        })
    }
    async fn save_baseline(
        &self,
        device: String,
        _: String,
        name: String,
        save: String,
    ) -> Option<String> {
        self.saves.lock().unwrap().push([device, name, save]);
        self.refuses_save.lock().unwrap().clone()
    }
}

/// A Mac with a simulator and an emulator, one of which its device sessions know.
pub(crate) struct Mac {
    pub(crate) device: &'static str,
    pub(crate) folder: tempfile::TempDir,
    pub(crate) backend: Arc<FakeBackend>,
    pub(crate) sessions: Arc<Sessions>,
    pub(crate) tools: Arc<ToolHost>,
    pub(crate) asked: Arc<Asked>,
}

impl Mac {
    pub(crate) fn new(device: &'static str, answer: Option<ApprovalDecision>) -> Self {
        Self::with(device, answer, false)
    }

    pub(crate) fn with(
        device: &'static str,
        answer: Option<ApprovalDecision>,
        single_use: bool,
    ) -> Self {
        let mut devices = sample_devices("fake");
        let mut emulator = devices[0].clone();
        emulator.id = EMULATOR.into();
        emulator.name = "Fake Pixel".into();
        emulator.kind = DeviceKind::Emulator;
        emulator.platform = DevicePlatform::Android;
        devices.push(emulator);
        let backend = Arc::new(FakeBackend::with_devices("fake", devices));
        prepare(&backend.fake_session(device).unwrap());
        let asked = Arc::new(Asked(answer, Mutex::default()));
        let mut tools = ToolHost::new(
            DeviceRegistry::new(vec![backend.clone()]),
            asked.clone(),
            Arc::new(NoObserver),
        );
        tools.paths = HostPaths::for_home(HOME.into());
        tools.holds = Some(Arc::new(
            tether_core::device_holds::fake::FakeDeviceHolds::default(),
        ));
        Self {
            device,
            folder: tempfile::tempdir().unwrap(),
            backend,
            sessions: Arc::new(Sessions {
                device,
                single_use,
                held: AtomicBool::new(false),
                restores: Mutex::default(),
                offline: Mutex::default(),
                refuses_save: Mutex::default(),
                saves: Mutex::default(),
            }),
            tools: Arc::new(tools),
            asked,
        }
    }

    pub(crate) fn lease(&self) -> PathBuf {
        self.folder.path().join("Lease Files")
    }

    /// The circuit's agent, before it holds the device.
    pub(crate) fn open(&self, shell: Option<Arc<dyn DevicePorts>>) -> Arc<dyn DeviceAgent> {
        crate::open(self.opening(None, shell)).expect("the device opens an agent")
    }

    /// The same on a machine whose owner turned ports on.
    pub(crate) fn open_with_ports(
        &self,
        ports: Option<Arc<dyn DevicePorts>>,
    ) -> Arc<dyn DeviceAgent> {
        crate::open(self.opening(ports, None)).expect("the device opens an agent")
    }

    pub(crate) fn opening(
        &self,
        ports: Option<Arc<dyn DevicePorts>>,
        shell: Option<Arc<dyn DevicePorts>>,
    ) -> crate::Opening {
        crate::Opening {
            host: self.sessions.clone(),
            tools: self.tools.clone(),
            device: self.device.into(),
            watch_size: FrameSize::negotiated(None),
            lab: None,
            watching: true,
            unattended: false,
            ports,
            adb: None,
            start_seconds: 360,
            folder: self.lease(),
            shell,
            screens: None,
        }
    }

    async fn held(&self) -> Arc<dyn DeviceAgent> {
        let agent = self.open(None);
        agent.claim().await.unwrap();
        agent
    }

    pub(crate) fn session(&self) -> Arc<FakeSession> {
        self.backend.fake_session(self.device).unwrap()
    }

    fn lists(&self) -> usize {
        std::fs::read_dir(self.folder.path().join("Lease Files-restore"))
            .map_or(0, |entries| entries.count())
    }
}

/// What the steps read and change.
fn prepare(session: &FakeSession) {
    session.set_locale_support(
        DeviceLocale::new("en", Some("US".into())),
        LocaleChange::default(),
    );
    session.add_user_defaults(APP, APP, DomainKind::App, json!({"tour": false}));
    session.set_permission(APP, "camera", "denied");
    let data = SAMPLE_CRASH_REPORT.replace("NotesDemo", &format!("NotesDemo {HOME}/notes"));
    session.set_report_data(data.into_bytes());
}

/// Writes to the device's log and to its crash reports now, so within a hold that began before.
fn write_records(session: &FakeSession) {
    let mut logs = sample_logs();
    for entry in &mut logs {
        entry.date = SystemTime::now();
    }
    logs[0].message = format!("Opened {HOME}/Library/Developer/CoreSimulator/Devices/X/data");
    session.set_logs(logs);
    let mut reports = sample_reports();
    for report in &mut reports {
        report.date = SystemTime::now();
    }
    session.set_reports(reports);
}

async fn step(agent: &Arc<dyn DeviceAgent>, tool: &str, arguments: Value) -> Reply {
    let request = Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    agent.call(request, CancellationToken::new()).await
}

fn text(reply: Reply) -> Result<String, String> {
    match reply {
        Reply::Done { text } => Ok(text),
        Reply::Failed { message } => Err(message),
        _ => panic!("a step answers done or failed"),
    }
}

/// Every step with arguments the fake device takes, and the device it is for.
pub(crate) fn steps() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("list_apps", json!({"include_system": true}), SIMULATOR),
        ("get_foreground_app", json!({}), SIMULATOR),
        ("uninstall_app", json!({"bundle_id": APP}), SIMULATOR),
        (
            "set_app_permission",
            json!({"bundle_id": APP, "action": "grant", "service": "camera"}),
            SIMULATOR,
        ),
        ("list_app_permissions", json!({"bundle_id": APP}), SIMULATOR),
        ("get_user_defaults", json!({"bundle_id": APP}), SIMULATOR),
        (
            "set_user_default",
            json!({"bundle_id": APP, "key": "tour", "value": true}),
            SIMULATOR,
        ),
        (
            "delete_user_default",
            json!({"bundle_id": APP, "key": "tour"}),
            SIMULATOR,
        ),
        ("get_device_settings", json!({}), SIMULATOR),
        (
            "set_device_setting",
            json!({"setting": "appearance", "value": "dark"}),
            SIMULATOR,
        ),
        ("set_device_language", json!({"locale": "de_DE"}), SIMULATOR),
        ("set_time_zone", json!({"zone": "Asia/Tokyo"}), SIMULATOR),
        (
            "set_location",
            json!({"latitude": 48.0, "longitude": 11.0}),
            SIMULATOR,
        ),
        ("clear_location", json!({}), SIMULATOR),
        (
            "play_route",
            json!({"points": [
                {"latitude": 1.0, "longitude": 2.0},
                {"latitude": 1.5, "longitude": 2.5}
            ]}),
            SIMULATOR,
        ),
        ("set_status_bar", json!({"clean": true}), SIMULATOR),
        ("clear_status_bar", json!({}), SIMULATOR),
        ("reset_keychain", json!({}), SIMULATOR),
        ("simulate_memory_warning", json!({}), SIMULATOR),
        (
            "simulate_biometric",
            json!({"sensor": "face_id", "action": "enroll"}),
            SIMULATOR,
        ),
        (
            "send_push_notification",
            json!({"bundle_id": APP, "payload": {"aps": {"alert": "Hello"}}}),
            SIMULATOR,
        ),
        (
            "incoming_call",
            json!({"action": "ring", "number": "5550100"}),
            EMULATOR,
        ),
        (
            "incoming_sms",
            json!({"number": "5550100", "text": "Hi"}),
            EMULATOR,
        ),
        ("read_logs", json!({}), SIMULATOR),
        ("list_crash_reports", json!({}), SIMULATOR),
        (
            "read_crash_report",
            json!({"latest": true, "raw": true}),
            SIMULATOR,
        ),
    ]
}

#[tokio::test]
async fn every_step_runs_and_answers_without_a_name_of_the_mac() {
    let steps = steps();
    let mut named: Vec<_> = steps.iter().map(|(tool, ..)| *tool).collect();
    named.sort_unstable();
    let mut all: Vec<_> = guest::names().collect();
    all.sort_unstable();
    assert_eq!(named, all);
    for (tool, arguments, device) in steps {
        let mac = Mac::new(device, Some(ApprovalDecision::AllowOnce));
        let agent = mac.held().await;
        write_records(&mac.session());
        let answer = text(step(&agent, tool, arguments).await)
            .unwrap_or_else(|sentence| panic!("{tool}: {sentence}"));
        for private in [HOME, "someone", device, "Fake iPhone", "Fake Pixel"] {
            assert!(!answer.contains(private), "{tool}: {answer}");
        }
    }
}

/// The names here and in the Mac's tools are kept by hand on both sides.
#[test]
fn every_step_and_every_refusal_is_a_tool_of_the_mac() {
    let guide = ["simctl", "adb", "spawn", "run_command"];
    for name in guest::names().chain(guest::never_offered()) {
        assert!(
            Tool::from_name(name).is_some() || guide.contains(&name),
            "{name}"
        );
    }
}

#[test]
fn unavailable_logs_explain_the_simulator_sandbox() {
    use tether_core::model::DeviceError;
    let failure = |operation: &str| ToolFailure::from(DeviceError::Unsupported(operation.into()));
    assert_eq!(
        sentence(&failure("reading logs in the simulator sandbox")),
        "System logs are unavailable in the simulator sandbox."
    );
    assert_eq!(sentence(&failure("reading logs")), guest::NOT_THIS_DEVICE);
}

#[tokio::test]
async fn logs_and_reports_say_what_happened_without_the_macs_folders() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let agent = mac.held().await;
    write_records(&mac.session());
    let logs = text(step(&agent, "read_logs", json!({})).await).unwrap();
    assert!(logs.contains("Opened ~"), "{logs}");
    assert!(logs.contains("server returned 503"), "{logs}");
    let listed = text(step(&agent, "list_crash_reports", json!({})).await).unwrap();
    let listed: Value = serde_json::from_str(&listed).unwrap();
    let id = listed["reports"][0]["id"].as_str().unwrap();
    assert!(guest::is_report_id(id), "{id}");
    let read = step(&agent, "read_crash_report", json!({"id": id, "raw": true})).await;
    let read: Value = serde_json::from_str(&text(read).unwrap()).unwrap();
    assert_eq!(read["id"], id);
    assert!(read["original"].as_str().unwrap().contains("NotesDemo ~"));
    let other = json!({"id": "0123456789abcdef0123456789abcdef"});
    assert_eq!(
        text(step(&agent, "read_crash_report", other).await),
        Err(guest::NO_SUCH_REPORT.into())
    );
}

#[tokio::test]
async fn what_happened_before_the_hold_stays_unseen() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let mut reports = sample_reports();
    for report in &mut reports {
        report.date = SystemTime::now() - Duration::from_secs(3600);
    }
    mac.session().set_reports(reports);
    let agent = mac.held().await;
    assert_eq!(
        text(step(&agent, "read_crash_report", json!({"latest": true})).await),
        Err(guest::NO_REPORT_YET.into())
    );
}

/// The words are those of `sendPushNotification` in the simulator's Swift package.
#[test]
fn a_notification_an_app_may_not_show_is_told_apart() {
    let told = |message: &str| super::sentence(&ToolFailure::Failed(message.into()));
    let refused = "com.example.app is not allowed to show notifications on Test iPhone. Grant its \
                   notifications permission, then send it again.";
    assert_eq!(told(refused), guest::MAY_NOT_NOTIFY);
    assert_eq!(
        told("Could not send the notification to com.example.app on Test iPhone: No."),
        guest::FAILED
    );
}

#[tokio::test]
async fn long_answers_are_cut_and_say_so() {
    let line = |at: usize| json!({"message": format!("{at} {}", "x".repeat(1000))});
    let entries: Vec<Value> = (0..2000).map(line).collect();
    let read = logs(json!({"entries": entries, "omitted": 0, "at_limit": false}));
    assert_eq!(read["cut"], true);
    assert!(read.to_string().len() <= guest::MAX_LOG_BYTES + 64);
    // The newest lines are the ones that stay.
    let kept = read["entries"].as_array().unwrap();
    let last = kept.last().unwrap()["message"].as_str().unwrap();
    assert!(last.starts_with("1999 "));
    let (text, more) = cut(Some("é".repeat(10)), 5);
    assert_eq!((text.as_deref(), more), (Some("éé"), true));
}

#[tokio::test]
async fn a_step_that_asks_the_mac_waits_for_the_persons_yes() {
    for tool in ["uninstall_app", "reset_keychain", "simulate_biometric"] {
        let (_, arguments, _) = steps()
            .into_iter()
            .find(|(name, ..)| *name == tool)
            .unwrap();
        for (answer, sentence) in [
            (ApprovalDecision::Deny, guest::DECLINED),
            (ApprovalDecision::NobodyToAsk, guest::NEEDS_APPROVAL),
        ] {
            let mac = Mac::new(SIMULATOR, Some(answer));
            let agent = mac.held().await;
            let before = mac.session().events();
            assert_eq!(
                text(step(&agent, tool, arguments.clone()).await),
                Err(sentence.into()),
                "{tool}"
            );
            assert_eq!(mac.session().events(), before, "{tool}");
            assert_eq!(mac.asked.1.lock().unwrap().len(), 1, "{tool}");
        }
    }
}

#[tokio::test]
async fn an_app_of_the_system_or_one_that_is_not_there_is_left_alone() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let agent = mac.held().await;
    for app in ["com.apple.mobilesafari", "com.example.Missing"] {
        for (tool, arguments) in [
            ("uninstall_app", json!({"bundle_id": app})),
            (
                "set_app_permission",
                json!({"bundle_id": app, "action": "grant", "service": "photos"}),
            ),
        ] {
            assert_eq!(
                text(step(&agent, tool, arguments).await),
                Err(guest::NOT_AN_INSTALLED_APP.into())
            );
        }
    }
    assert_eq!(mac.session().events(), []);
    assert_eq!(mac.lists(), 0);
}

#[tokio::test]
async fn a_hold_that_ended_or_never_began_runs_nothing() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let agent = mac.open(None);
    for (tool, arguments, _) in steps() {
        assert_eq!(
            text(step(&agent, tool, arguments).await),
            Err(guest::DECLINED.into()),
            "{tool}"
        );
    }
    assert_eq!(mac.session().events(), []);
}

#[tokio::test]
async fn android_reports_its_language_but_does_not_take_a_change() {
    let mac = Mac::new(EMULATOR, None);
    let agent = mac.held().await;
    let read = || step(&agent, "get_device_settings", json!({}));
    let before = text(read().await).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&before).unwrap()["language"],
        "en"
    );
    let change = step(&agent, "set_device_language", json!({"locale": "fr_CA"})).await;
    assert_eq!(text(change).unwrap_err(), guest::NOT_THIS_DEVICE);
    assert_eq!(text(read().await).unwrap(), before);
    assert_eq!(mac.lists(), 0);
    agent.release().await;
}

#[tokio::test]
async fn a_reusable_emulator_checks_once_and_confirms_every_requested_position() {
    use tether_core::model::DeviceUtility;

    let mac = Mac::new(EMULATOR, None);
    let agent = mac.held().await;
    let session = mac.session();
    session.clear_events();
    for latitude in [48, 49] {
        text(
            step(
                &agent,
                "set_location",
                json!({"latitude":latitude, "longitude":11}),
            )
            .await,
        )
        .unwrap();
    }
    let actions: Vec<_> = session
        .events()
        .into_iter()
        .filter_map(|event| match event {
            FakeEvent::Utility(DeviceUtility::Setting { action, value, .. }) => {
                Some((action, value))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        actions,
        [
            ("location_switch".into(), None),
            ("location_cache".into(), None),
            ("location_fix".into(), Some("48,11".into())),
            ("location_fix".into(), Some("49,11".into())),
        ]
    );
    let restores = std::mem::take(&mut *mac.sessions.restores.lock().unwrap());
    assert_eq!(restores.len(), 1);
    assert!(restores[0].run().await);
    assert_eq!(mac.lists(), 0);
    agent.release().await;
}

#[tokio::test]
async fn a_device_that_stays_goes_back_when_the_hold_ends() {
    let mac = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let agent = mac.held().await;
    for (tool, arguments, _) in steps() {
        if matches!(
            tool,
            "set_app_permission"
                | "set_device_setting"
                | "set_device_language"
                | "set_time_zone"
                | "set_location"
                | "set_status_bar"
                | "simulate_biometric"
        ) {
            text(step(&agent, tool, arguments).await).unwrap();
        }
    }
    let session = mac.session();
    assert_ne!(session.settings_now(), sample_settings());
    assert!(session.biometrics_enrolled());
    assert_eq!(mac.lists(), 1);
    // The device sessions heard of it once, and run it when the hold ends, however it ends.
    let restores = std::mem::take(&mut *mac.sessions.restores.lock().unwrap());
    assert_eq!(restores.len(), 1);
    assert!(restores[0].run().await);
    assert_eq!(session.settings_now(), sample_settings());
    assert_eq!(
        session.locale_now(),
        Some(DeviceLocale::new("en", Some("US".into())))
    );
    assert_eq!(session.time_zone_now(), None);
    assert_eq!(session.status_bar_now(), None);
    assert!(!session.biometrics_enrolled());
    assert_eq!(
        session.permissions_now(APP),
        [("camera".to_owned(), "denied".to_owned())]
    );
    assert_eq!(mac.lists(), 0);
    // A step that comes late finds the hold over.
    let late = step(&agent, "set_status_bar", json!({"clean": true})).await;
    assert_eq!(text(late), Err(guest::DECLINED.into()));
    assert_eq!(session.status_bar_now(), None);
}

#[tokio::test]
async fn a_device_that_is_deleted_after_its_hold_is_not_put_back() {
    let mac = Mac::with(SIMULATOR, Some(ApprovalDecision::AllowOnce), true);
    let agent = mac.held().await;
    let dark = json!({"setting": "appearance", "value": "dark"});
    text(step(&agent, "set_device_setting", dark).await).unwrap();
    assert!(mac.sessions.restores.lock().unwrap().is_empty());
    assert_eq!(mac.lists(), 0);
}

#[tokio::test]
async fn only_a_device_that_is_deleted_after_its_hold_can_be_saved() {
    let whole = json!({"name": "shop@1", "save": "5f2a"});
    let kept = Mac::new(SIMULATOR, Some(ApprovalDecision::AllowOnce));
    let agent = kept.held().await;
    assert_eq!(
        text(step(&agent, SAVE_BASELINE, whole.clone()).await),
        Err(SAVE_NOT_OFFERED.into())
    );
    assert!(kept.sessions.saves.lock().unwrap().is_empty());

    let mac = Mac::with(SIMULATOR, Some(ApprovalDecision::NobodyToAsk), true);
    let agent = mac.held().await;
    // The hub names each save, so that somebody can be told how it ended.
    let nameless = json!({"name": "shop@1"});
    assert!(text(step(&agent, SAVE_BASELINE, nameless).await).is_err());
    assert!(mac.sessions.saves.lock().unwrap().is_empty());
    *mac.sessions.refuses_save.lock().unwrap() = Some(SAVE_NAME_TAKEN.into());
    assert_eq!(
        text(step(&agent, SAVE_BASELINE, whole.clone()).await),
        Err(SAVE_NAME_TAKEN.into())
    );
    *mac.sessions.refuses_save.lock().unwrap() = None;
    assert_eq!(
        text(step(&agent, SAVE_BASELINE, whole).await),
        Ok(SAVE_BEGAN.into())
    );
    let saves = mac.sessions.saves.lock().unwrap();
    assert_eq!(saves.len(), 2);
    assert_eq!(saves[1], [SIMULATOR, "shop@1", "5f2a"].map(String::from));
}

#[tokio::test]
async fn a_disposable_worker_says_that_nobody_can_say_yes_there() {
    let mac = Mac::with(SIMULATOR, Some(ApprovalDecision::NobodyToAsk), true);
    let agent = mac.held().await;
    let before = mac.session().events();
    assert_eq!(
        text(step(&agent, "uninstall_app", json!({"bundle_id": APP})).await),
        Err(guest::NOBODY_AT_A_WORKER.into())
    );
    assert_eq!(mac.session().events(), before);
}

#[tokio::test]
async fn a_question_nobody_answers_goes_with_the_client_and_holds_up_no_cleanup() {
    let mac = Mac::new(SIMULATOR, None);
    let agent = mac.held().await;
    let cancel = CancellationToken::new();
    let request = Request {
        tool: "reset_keychain".into(),
        arguments: Map::new(),
    };
    let leave = async {
        while mac.asked.1.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancel.cancel();
    };
    let (reply, ()) = tokio::join!(agent.call(request, cancel.clone()), leave);
    assert_eq!(text(reply), Err(guest::CANCELLED.into()));
    let events = mac.session().events();
    assert!(!events.contains(&FakeEvent::KeychainReset), "{events:?}");
    let restores = std::mem::take(&mut *mac.sessions.restores.lock().unwrap());
    let restored = tokio::time::timeout(Duration::from_secs(60), restores[0].run()).await;
    assert_eq!(restored, Ok(true));
}

#[test]
fn a_step_ended_at_the_owner_s_limit_leaves_its_outcome_open() {
    let stopped = ToolFailure::Failed(
        "The command on Fake Pixel was stopped after 10 seconds, the longest this Mac allows one command. It may have taken effect: look at the device before you repeat it."
            .into(),
    );
    assert!(stopped.stopped_at_limit());
    assert_eq!(sentence(&stopped), COMMAND_STOPPED);
}
