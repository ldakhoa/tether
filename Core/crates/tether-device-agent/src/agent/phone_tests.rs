//! What a hold may do with an enrolled lab phone, and that nothing reaches a real device which
//! nobody enrolled. The tools are the real ones, over a fake phone and a fake enrollment.

use std::collections::VecDeque;

use tether_core::device::DeviceRegistry;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest, NoObserver};
use tether_core::lab::hold::LabOptions;
use tether_core::lab::hold::fake::{FakeProbe, android, iphone};
use tether_core::lab::{LabHost, LabStore, enroll};
use tether_core::model::{AppInfo, DeviceError};
use tether_core::testing::{FakeBackend, FakeEvent, FakeSession, sample_devices};
use tether_core::tools::HostPaths;
use tether_hub_link::agent::{
    APP_CONTROL_DECLINED, BUILD_FOR_OTHER_PLATFORM, PROFILE_WITHOUT_PHONE,
};
use tether_hub_link::lease::markers;
use tether_hub_link::lease::scope::{LeaseConfig, Registry};

use super::*;
use crate::package::tests::{APP, HARDWARE, info, profile, signed, with_phone, zip};
use crate::restore::HoldRestore;

const PHONE: &str = "FAKE-PHONE";
const KEPT: &str = "com.example.kept";

/// The machine's device sessions, which grant everything: what is refused here is refused by the
/// agent or the lab.
#[derive(Default)]
struct Sessions {
    recording: AtomicBool,
}

#[async_trait]
impl AgentHost for Sessions {
    async fn access(&self, _: String, _: String, _: HoldRequest) -> HoldAnswer {
        HoldAnswer::Granted
    }

    async fn begin_start(&self, _: String, _: String) -> StartAnswer {
        StartAnswer::Go { note: None }
    }

    async fn start_refusal(&self, _: String, _: String, _: bool) -> Option<String> {
        None
    }

    async fn end_start(&self, _: String, _: String) {}

    async fn release(&self, _: String, _: String) {}

    fn single_use(&self) -> bool {
        false
    }

    /// Nothing is set aside on a phone: its steps change nothing that has to be put back.
    async fn restore_after_hold(&self, _: String, _: String, _: HoldRestore) -> bool {
        false
    }

    async fn flow_video(&self, _: String, _: String, request: VideoRequest) -> VideoAnswer {
        match request {
            VideoRequest::Start => {
                self.recording.store(true, Ordering::SeqCst);
                VideoAnswer::Started
            }
            _ if !self.recording.load(Ordering::SeqCst) => VideoAnswer::Unavailable,
            VideoRequest::Stop => VideoAnswer::Finished {
                bytes: 5,
                limited: false,
            },
            VideoRequest::Read { .. } => VideoAnswer::Chunk {
                data: b"video".to_vec(),
            },
        }
    }
}

/// Answers each question in turn, and allows once the answers are used up.
#[derive(Default)]
struct Person {
    answers: Mutex<VecDeque<ApprovalDecision>>,
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl ApprovalProvider for Person {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.asked.lock().unwrap().push(request.title);
        let answer = self.answers.lock().unwrap().pop_front();
        answer.unwrap_or(ApprovalDecision::AllowOnce)
    }
}

struct Lab {
    folder: tempfile::TempDir,
    host: Arc<LabHost>,
    tools: Arc<ToolHost>,
    phone: Arc<FakeSession>,
    person: Arc<Person>,
    alias: String,
}

/// A machine with one connected phone, enrolled as `alias`.
async fn lab(platform: LabPlatform) -> Lab {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path().join("lab");
    let store = LabStore::new(&state);
    let mut devices = sample_devices("fake");
    let attached = match platform {
        LabPlatform::Ios => iphone(PHONE, HARDWARE),
        LabPlatform::Android => {
            devices[2].platform = DevicePlatform::Android;
            android(PHONE)
        }
    };
    devices[2].state = DeviceState::Booted;
    devices[2].unavailability_reason = None;
    assert_eq!(devices[2].id, PHONE);
    let probe = FakeProbe::with(vec![attached]);
    probe.state().apps.insert(PHONE.into(), vec![KEPT.into()]);
    let request = enroll::Request {
        id: PHONE,
        tags: None,
        allow_network: false,
        automatic: false,
        keep_new_apps: None,
    };
    let checked = enroll::check(&store, None, &*probe, &request)
        .await
        .unwrap();
    let enrolled = enroll::enroll(&store, None, &*probe, &request, &checked, 1)
        .await
        .unwrap();
    let host = Arc::new(LabHost::new(store, probe, LabOptions::default()));
    host.tick().await;
    let backend = Arc::new(FakeBackend::new());
    backend.set_devices(devices);
    let person = Arc::new(Person::default());
    let mut tools = ToolHost::new(
        DeviceRegistry::new(vec![backend.clone()]),
        person.clone(),
        Arc::new(NoObserver),
    );
    tools.paths = HostPaths::for_home(folder.path().join("home"));
    tools.holds = Some(Arc::new(
        tether_core::device_holds::fake::FakeDeviceHolds::default(),
    ));
    Lab {
        folder,
        host,
        tools: Arc::new(tools),
        phone: backend.fake_session(PHONE).unwrap(),
        person,
        alias: enrolled.phone.alias,
    }
}

impl Lab {
    fn open(&self, device: &str) -> Arc<dyn DeviceAgent> {
        open(Opening {
            host: Arc::new(Sessions::default()),
            tools: self.tools.clone(),
            device: device.into(),
            watch_size: FrameSize::negotiated(None),
            lab: Some(self.host.clone()),
            watching: true,
            unattended: false,
            ports: None,
            adb: None,
            start_seconds: 360,
            folder: self.lease_folder(),
            shell: None,
            screens: None,
        })
        .unwrap()
    }

    fn lease_folder(&self) -> PathBuf {
        self.folder.path().join("Lease Files")
    }

    async fn hold(&self) -> Arc<dyn DeviceAgent> {
        let agent = self.open(&self.alias);
        agent.claim().await.unwrap();
        agent
    }

    /// The apps the phone lists, besides one of its system.
    fn lists(&self, apps: &[&str]) {
        let app = |id: &str, system| AppInfo {
            bundle_id: id.into(),
            name: "Test".into(),
            version: None,
            is_system_app: system,
            is_developer_app: !system,
            is_removable: !system,
            process_id: None,
        };
        let mut listed = vec![app("com.apple.Preferences", true)];
        listed.extend(apps.iter().map(|id| app(id, false)));
        self.phone.set_apps(listed);
    }

    fn app_events(&self) -> Vec<&'static str> {
        let named = |event: &FakeEvent| match event {
            FakeEvent::Install(_) => Some("install"),
            FakeEvent::Uninstall(_) => Some("uninstall"),
            FakeEvent::ClearAppData(_) => Some("clear"),
            _ => None,
        };
        self.phone.events().iter().filter_map(named).collect()
    }

    fn questions(&self) -> usize {
        self.person.asked.lock().unwrap().len()
    }

    fn answers(&self, answers: &[ApprovalDecision]) {
        self.person.answers.lock().unwrap().extend(answers);
    }
}

fn ipa(contents: &[u8]) -> Staged {
    Staged::for_tests("build-1.ipa", contents, Target::Device)
}

async fn install(agent: &Arc<dyn DeviceAgent>, build: &Staged) -> Result<String, String> {
    text(agent.install(build, CancellationToken::new()).await)
}

async fn call(agent: &Arc<dyn DeviceAgent>, tool: &str, arguments: Value) -> Reply {
    let request = Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    };
    agent.call(request, CancellationToken::new()).await
}

async fn on_app(agent: &Arc<dyn DeviceAgent>, tool: &str, app: &str) -> Result<String, String> {
    text(call(agent, tool, json!({"bundle_id": app})).await)
}

fn text(reply: Reply) -> Result<String, String> {
    match reply {
        Reply::Done { text } => Ok(text),
        Reply::Failed { message } => Err(message),
        _ => Ok(String::new()),
    }
}

fn refused(sentence: &str) -> Result<String, String> {
    Err(sentence.into())
}

/// Every request a hub can send that would do something, with arguments the agent accepts.
fn requests() -> Vec<(&'static str, Value)> {
    let app = || json!({"bundle_id": APP});
    let inside = crate::guest::tests::steps()
        .into_iter()
        .filter(|(step, ..)| *step != UNINSTALL_APP)
        .map(|(step, arguments, _)| (step, arguments));
    let requests = vec![
        ("screenshot", json!({"format": "png"})),
        ("query_ui_tree", json!({})),
        ("tap", json!({"x": 10, "y": 10})),
        ("double_tap", json!({"x": 10, "y": 10})),
        ("pinch", json!({"x": 10, "y": 10, "scale": 2.0})),
        ("scroll", json!({"direction": "down"})),
        ("settle", json!({"timeout_ms": 1})),
        ("go_back", json!({})),
        ("rotate", json!({"orientation": "landscape"})),
        ("fold", json!({"value": "closed"})),
        ("hide_keyboard", json!({})),
        ("toggle_keyboard", json!({})),
        (
            "swipe",
            json!({"from_x": 1, "from_y": 1, "to_x": 5, "to_y": 5}),
        ),
        ("type_text", json!({"text": "a"})),
        ("press_key", json!({"key": "return"})),
        ("press_button", json!({"button": "home"})),
        ("launch_app", app()),
        ("terminate_app", app()),
        ("open_url", json!({"url": "https://example.com/"})),
        ("clear_app_data", app()),
        (UNINSTALL_APP, app()),
        ("boot_device", json!({})),
        ("shutdown_device", json!({})),
        (SAVE_BASELINE, json!({"name": "shop@1"})),
        ("check_flow", json!({})),
        (PREPARE_NETWORK, json!({})),
        (FLOW_NETWORK, json!({})),
        (PREPARE_CAPTURE, json!({})),
        (VIDEO_START, json!({})),
        (VIDEO_STOP, json!({})),
        (VIDEO_READ, json!({"seq": 0})),
    ];
    requests.into_iter().chain(inside).collect()
}

/// The guide's table of tools, which another test holds to what a client can send. A tool added
/// there is missing here until it is refused on a phone nobody holds, too.
#[test]
fn the_requests_tried_here_are_all_a_client_can_send() {
    let page = include_str!("../../../../../docs/fleet-device-protocol.md");
    let (_, table) = page.split_once("| Tool | Arguments |").unwrap();
    let rows = table.lines().skip(2).take_while(|row| row.starts_with('|'));
    let tried = requests();
    let mut documented = Vec::new();
    for tool in rows.filter_map(|row| row.split('`').nth(1)) {
        // The first two bring a build and are tried on their own.
        if !matches!(
            tool,
            "install_app" | "restart_with_build" | "disconnect_device"
        ) {
            assert!(tried.iter().any(|(name, _)| *name == tool), "{tool}");
            documented.push(tool);
        }
    }
    assert!(documented.len() > 15, "{documented:?}");
    for (tool, arguments) in tried {
        let request = Request {
            tool: tool.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        // What the flow runner sends itself is no operation.
        assert_eq!(
            request.operation().is_some(),
            documented.contains(&tool),
            "{tool}"
        );
    }
}

#[tokio::test]
async fn a_real_phone_nobody_enrolled_is_refused_for_every_request() {
    let lab = lab(LabPlatform::Ios).await;
    lab.lists(&[APP]);
    // The hub names the phone by its real ID, which no lab phone has as its name.
    let agent = lab.open(PHONE);
    assert!(agent.claim().await.is_err());
    for (tool, arguments) in requests() {
        let reply = call(&agent, tool, arguments).await;
        assert!(matches!(reply, Reply::Failed { .. }), "{tool} was answered");
    }
    assert!(agent.frame().await.is_none());
    assert!(!agent.installed(APP, CancellationToken::new()).await);
    let build = ipa(&signed(APP));
    assert_eq!(install(&agent, &build).await, refused(BUILD_FOR_DEVICES));
    let build = Staged::for_tests("build-1.ipa", &signed(APP), Target::Virtual);
    assert!(install(&agent, &build).await.is_err());
    let restarted = agent
        .restart_with_build(&build, APP, &Default::default(), CancellationToken::new())
        .await;
    assert!(!restarted.changed && matches!(restarted.reply, Reply::Failed { .. }));
    // Nobody was asked, and the phone saw nothing.
    assert_eq!(lab.questions(), 0);
    assert!(lab.phone.events().is_empty(), "{:?}", lab.phone.events());
}

#[tokio::test]
async fn a_lab_phone_nobody_holds_is_refused_for_every_request() {
    let lab = lab(LabPlatform::Ios).await;
    lab.lists(&[APP]);
    let held = lab.hold().await;
    // Another lease on the same phone, and the first one once it has ended.
    let other = lab.open(&lab.alias);
    held.release().await;
    for agent in [&other, &held] {
        for (tool, arguments) in requests() {
            let reply = call(agent, tool, arguments).await;
            assert!(matches!(reply, Reply::Failed { .. }), "{tool} was answered");
        }
        let build = ipa(&signed(APP));
        assert_eq!(
            install(agent, &build).await,
            refused(APP_CONTROL_HOLD_ENDED)
        );
    }
    assert_eq!(lab.questions(), 0);
    assert!(lab.phone.events().is_empty(), "{:?}", lab.phone.events());
}

#[tokio::test]
async fn a_held_iphone_takes_only_a_build_that_is_signed_for_it() {
    let lab = lab(LabPlatform::Ios).await;
    let agent = lab.hold().await;
    let other_phone = zip(&[
        ("Payload/Lakeside.app/Info.plist", &info(APP)),
        (
            "Payload/Lakeside.app/embedded.mobileprovision",
            &profile(
                "2100-01-01T00:00:00Z",
                &with_phone("00000000-000000000000A002"),
            ),
        ),
    ]);
    let unsigned = zip(&[("Payload/Lakeside.app/Info.plist", &info(APP))]);
    for (build, sentence) in [
        (
            Staged::for_tests("build-1.ipa", &signed(APP), Target::Virtual),
            BUILD_FOR_SIMULATORS,
        ),
        (ipa(&unsigned), BUILD_FOR_SIMULATORS),
        (ipa(&other_phone), PROFILE_WITHOUT_PHONE),
        (ipa(&signed(KEPT)), APP_KEPT_ON_PHONE),
        (ipa(b"not an archive"), BUILD_UNREADABLE),
        (
            Staged::for_tests("build-1.apk", &signed(APP), Target::Device),
            BUILD_FOR_OTHER_PLATFORM,
        ),
    ] {
        assert_eq!(install(&agent, &build).await, refused(sentence));
        assert!(tether_hub_link::agent::nothing_installed(sentence));
    }
    assert_eq!(lab.questions(), 0);
    assert!(lab.app_events().is_empty());

    assert!(install(&agent, &ipa(&signed(APP))).await.is_ok());
    assert_eq!(lab.questions(), 1);
    assert_eq!(lab.app_events(), ["install"]);
    // The cleanup knows what to remove.
    let marker = lab.host.store().read().unwrap().holds[&lab.alias].clone();
    assert_eq!(marker.installed, [APP]);
}

#[tokio::test]
async fn an_iphone_app_is_cleared_by_installing_the_build_of_this_hold_again() {
    let lab = lab(LabPlatform::Ios).await;
    let agent = lab.hold().await;
    let clear = || on_app(&agent, "clear_app_data", APP);
    // An app somebody else put there: Tether has nothing to install again, so it stays.
    lab.lists(&[APP]);
    assert_eq!(clear().await, refused(REINSTALL_NOT_POSSIBLE));
    assert!(lab.app_events().is_empty());

    let build = ipa(&signed(APP));
    install(&agent, &build).await.unwrap();
    // The file outlives the request that brought it.
    drop(build);
    lab.lists(&[APP]);
    lab.answers(&[ApprovalDecision::Deny]);
    assert_eq!(clear().await, refused(APP_CONTROL_DECLINED));
    assert_eq!(lab.app_events(), ["install"]);
    for _ in 0..2 {
        lab.lists(&[APP]);
        assert_eq!(clear().await.as_deref(), Ok(REINSTALLED));
    }
    let again = ["uninstall", "install"];
    assert_eq!(
        lab.app_events(),
        [&["install"][..], &again, &again].concat()
    );
    // One question for each clear, and one for the install.
    assert_eq!(lab.questions(), 4);

    // The app is gone and could not be put back. The next clear does not try on nothing.
    lab.lists(&[APP]);
    lab.phone
        .set_install_failure(Some(DeviceError::OperationFailed("No.".into())));
    assert_eq!(clear().await, refused(REINSTALL_FAILED));
    assert_eq!(clear().await, refused(REINSTALL_NOT_POSSIBLE));
}

#[tokio::test]
async fn an_app_that_may_still_be_installed_again_is_waited_for_after_the_hold() {
    let lab = lab(LabPlatform::Ios).await;
    let folder = lab.lease_folder();
    let registry = Registry::open(&LeaseConfig {
        folder: folder.clone(),
        features: Vec::new(),
        ports: None,
        keep_free: 0,
    })
    .unwrap();
    let agent = registry
        .wrap("circuit".into(), lab.alias.clone(), lab.open(&lab.alias))
        .unwrap();
    agent.claim().await.unwrap();
    install(&agent, &ipa(&signed(APP))).await.unwrap();
    let may_still_run = |checked_at| markers::may_still_run(&folder, &lab.alias, checked_at);
    assert!(!may_still_run(1));

    // Only the call that installs the kept build again is marked like an install.
    let request = |tool: &str, app: &str| Request {
        tool: tool.into(),
        arguments: json!({"bundle_id": app}).as_object().unwrap().clone(),
    };
    assert!(agent.kept_build(&request("clear_app_data", APP)).is_some());
    for (tool, app) in [
        ("clear_app_data", "com.example.other"),
        ("launch_app", APP),
        (UNINSTALL_APP, APP),
    ] {
        assert!(agent.kept_build(&request(tool, app)).is_none(), "{tool}");
    }

    lab.lists(&[APP]);
    lab.phone
        .set_install_failure(Some(DeviceError::TimedOut("the install".into())));
    assert_eq!(
        on_app(&agent, "clear_app_data", APP).await,
        refused(REINSTALL_FAILED)
    );
    agent.release().await;
    assert!(may_still_run(1));
    // The operator looked at the phone since.
    assert!(!may_still_run(i64::MAX));
}

#[tokio::test]
async fn a_held_phone_gives_back_only_apps_that_were_put_there_for_testing() {
    let lab = lab(LabPlatform::Ios).await;
    let agent = lab.hold().await;
    install(&agent, &ipa(&signed(APP))).await.unwrap();
    lab.lists(&[APP, KEPT]);
    for (app, sentence) in [
        (KEPT, APP_KEPT_ON_PHONE),
        // An iPhone takes both for one app.
        ("com.example.KEPT", APP_KEPT_ON_PHONE),
        ("com.apple.Preferences", UNINSTALL_NOT_INSTALLED),
        ("com.example.missing", UNINSTALL_NOT_INSTALLED),
    ] {
        assert_eq!(
            on_app(&agent, UNINSTALL_APP, app).await,
            refused(sentence),
            "{app}"
        );
    }
    assert_eq!(lab.questions(), 1);
    lab.answers(&[ApprovalDecision::Deny]);
    assert_eq!(
        on_app(&agent, UNINSTALL_APP, APP).await,
        refused(APP_CONTROL_DECLINED)
    );
    assert_eq!(lab.app_events(), ["install"]);
    assert!(on_app(&agent, UNINSTALL_APP, APP).await.is_ok());
    assert_eq!(lab.app_events(), ["install", "uninstall"]);
}

#[tokio::test]
async fn a_simulator_takes_no_build_for_phones() {
    let lab = lab(LabPlatform::Ios).await;
    let agent = lab.open("FAKE-IPHONE");
    agent.claim().await.unwrap();
    assert_eq!(
        install(&agent, &ipa(&signed(APP))).await,
        refused(BUILD_FOR_DEVICES)
    );
    assert_eq!(lab.questions(), 0);
}

#[tokio::test]
async fn an_android_phone_takes_an_apk_and_clears_one_app_itself() {
    let lab = lab(LabPlatform::Android).await;
    let agent = lab.hold().await;
    let apk = |app: &str| {
        let manifest = tether_hub_link::axml::manifest_for_tests(&[app]);
        let contents = zip(&[("AndroidManifest.xml", &manifest)]);
        Staged::for_tests("build-1.apk", &contents, Target::Device)
    };
    assert_eq!(
        install(&agent, &apk(KEPT)).await,
        refused(APP_KEPT_ON_PHONE)
    );
    assert_eq!(
        install(&agent, &ipa(&signed(APP))).await,
        refused(BUILD_FOR_OTHER_PLATFORM)
    );
    install(&agent, &apk(APP)).await.unwrap();
    lab.lists(&[APP]);
    assert!(on_app(&agent, "clear_app_data", APP).await.is_ok());
    assert_eq!(lab.app_events(), ["install", "clear"]);
}

#[tokio::test]
async fn a_flow_and_its_video_run_on_a_held_phone_and_leave_its_settings_alone() {
    let lab = lab(LabPlatform::Ios).await;
    let agent = lab.hold().await;
    for (tool, answer) in [
        ("check_flow", "flow-ready"),
        (PREPARE_NETWORK, NETWORK_READY),
        (PREPARE_CAPTURE, CAPTURE_READY),
    ] {
        let reply = text(call(&agent, tool, json!({})).await);
        assert_eq!(reply.as_deref(), Ok(answer), "{tool}");
    }
    assert!(lab.phone.events().is_empty(), "{:?}", lab.phone.events());
    let started = text(call(&agent, VIDEO_START, json!({})).await);
    assert_eq!(started.as_deref(), Ok("video-started"));
    assert!(matches!(
        call(&agent, VIDEO_STOP, json!({})).await,
        Reply::FlowVideo { bytes: 5, .. }
    ));
    assert!(matches!(
        call(&agent, VIDEO_READ, json!({"seq": 0})).await,
        Reply::VideoChunk { .. }
    ));
    // Its radio is its owner's: a flow with network steps hears so before its first step.
    for arguments in [json!({}), json!({"offline":true}), json!({"offline":false})] {
        assert_eq!(
            text(call(&agent, FLOW_NETWORK, arguments).await),
            Err(NETWORK_UNAVAILABLE.to_owned())
        );
    }
    // What only a virtual device has is still refused, and the phone stays on.
    for tool in [
        local::CHECK,
        local::CHECK_SHUTDOWN,
        "boot_device",
        "shutdown_device",
    ] {
        let reply = call(&agent, tool, json!({})).await;
        assert!(matches!(reply, Reply::Failed { .. }), "{tool}");
    }
}

#[test]
fn only_so_many_builds_are_kept_and_the_last_one_replaces_the_one_before() {
    static ROOM: Semaphore = Semaphore::const_new(1);
    struct Nothing;
    #[async_trait]
    impl HeldPhones for Nothing {
        async fn holds(&self, _: &str) -> bool {
            false
        }
        async fn installing(&self, _: &str, _: &str) -> Result<(), AppRefusal> {
            Err(AppRefusal::Ended)
        }
        async fn uninstalling(&self, _: &str, _: &str) -> Result<(), AppRefusal> {
            Err(AppRefusal::Ended)
        }
    }
    let phone = |platform| LabPhone {
        gate: Arc::new(Nothing),
        platform,
        hardware: HARDWARE.into(),
        kept: Mutex::default(),
    };
    let (first, second) = (phone(LabPlatform::Ios), phone(LabPlatform::Ios));
    let build = ipa(b"build");
    first.keep(&build, "com.example.one".into(), &ROOM);
    // A phone that replaces its own copy needs no more room; another phone gets none.
    first.keep(&build, "com.example.two".into(), &ROOM);
    second.keep(&build, "com.example.two".into(), &ROOM);
    assert!(second.take("com.example.two").is_none());
    assert!(first.take("com.example.one").is_none());
    assert!(first.take("com.example.two").is_some());
    second.keep(&build, "com.example.two".into(), &ROOM);
    assert!(second.take("com.example.two").is_some());
    // Android clears an app itself.
    let android = phone(LabPlatform::Android);
    android.keep(&build, "com.example.one".into(), &ROOM);
    assert!(android.take("com.example.one").is_none());
    assert_eq!(ROOM.available_permits(), 1);
}
