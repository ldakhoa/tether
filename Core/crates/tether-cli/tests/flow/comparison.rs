use super::*;
use tether_core::host::{ApprovalProvider, ApprovalRequest};
use tether_core::model::{DeviceKind, DevicePlatform, DeviceState, TouchPhase};
use tether_core::testing::{FakeSession, sample_devices};

const CHECKOUT: &str = include_str!("../../../../../Tools/LakesideDemo/checkout.yaml");
const BOTH: &[&str] = &[
    "flow",
    "run",
    "checkout.yaml",
    "--each-device",
    "--device",
    "FAKE-IPHONE",
    "--device",
    "FAKE-ANDROID",
    "--json",
    "--junit",
    "result.xml",
];

fn fixture(world: &World) -> [Arc<FakeSession>; 3] {
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    let mut pixel = devices[0].clone();
    pixel.id = "FAKE-ANDROID".into();
    pixel.kind = DeviceKind::Emulator;
    pixel.name = "Test Pixel".into();
    pixel.platform = DevicePlatform::Android;
    devices.push(pixel);
    world.backend.set_devices(devices);
    std::fs::write(world.folder().join("checkout.yaml"), CHECKOUT).unwrap();
    ["FAKE-IPHONE", "FAKE-ANDROID", "FAKE-IPAD"].map(|id| world.backend.fake_session(id).unwrap())
}

fn listing(session: &FakeSession, reject: bool) {
    use tether_core::device::DeviceSession;
    let element = |label: &str, id: &str, y: f64| {
        let resource = if session.device().platform == DevicePlatform::Android {
            format!("com.example.lakeside:id/{id}")
        } else {
            id.to_owned()
        };
        UiElement::new("Button", Rect::new(20., y, 200., 60.))
            .identifier(resource)
            .label(label)
    };
    let page = UiElement::new("Application", Rect::new(0., 0., 402., 874.));
    session.set_ui_tree(
        page.clone()
            .children(vec![element("Reserve", "reserve", 200.)]),
    );
    session.set_tree_after_tap(page.children(vec![
        element(
            if reject {
                "Booking failed"
            } else {
                "You’re booked!"
            },
            "outcome_title",
            100.,
        ),
        element(
            if reject { "Try again" } else { "View trip" },
            "outcome_action",
            200.,
        ),
    ]));
}

fn taps(session: &FakeSession) -> usize {
    session
        .touches()
        .iter()
        .filter(|(phase, _)| *phase == TouchPhase::Began)
        .count()
}

#[test]
fn each_device_checkout_and_explicit_failed_only_rerun() {
    let world = allow();
    let [ios, android, other] = fixture(&world);
    let mut stale = BOTH.to_vec();
    stale[7] = "Test Pixel";
    stale.push("--exact-devices");
    assert_ne!(world.tether(&stale).code, 0);
    let counts = || (taps(&ios), taps(&android), taps(&other));
    for registrations in [r#"{"FAKE-IPHONE":"retired"}"#, "invalid"] {
        let refused = run(
            &world.socket,
            BOTH,
            &[("TETHER_CANVAS_REGISTRATIONS", registrations)],
        );
        assert_ne!(refused.code, 0);
        assert_eq!(counts(), (0, 0, 0));
    }
    for reject in [false, true] {
        listing(&ios, false);
        listing(&android, reject);
        let ran = world.tether(BOTH);
        assert_eq!(
            ran.code,
            if reject { 1 } else { 0 },
            "{} {}",
            ran.stdout,
            ran.stderr
        );
        let result = ran.json();
        assert_eq!(result["flows"][0]["status"], "passed");
        assert_eq!(
            result["flows"][1]["comparison"]["device_id"],
            "FAKE-ANDROID"
        );
        if !reject {
            assert_eq!(result["divergences"], json!([]));
            assert_eq!(counts(), (1, 1, 0));
            continue;
        }
        assert_eq!(counts(), (2, 2, 0));
        assert_eq!(result["divergences"][0]["step"], 3);
        let failed = &result["flows"][1];
        assert_eq!(failed["steps"][2]["status"], "failed");
        assert!(failed["steps"][2]["duration_ms"].is_number());
        assert_eq!(failed["steps"][3]["status"], "not_reached");
        let root = world.folder().join(failed["artifacts"].as_str().unwrap());
        let file = root.join("failure.json");
        let saved = std::fs::read(&file).unwrap();
        assert!(root.join("screen.png").exists());
        assert_eq!(
            std::fs::metadata(&root).unwrap().permissions().mode() & 0o077,
            0
        );
        let xml = std::fs::read_to_string(world.folder().join("result.xml")).unwrap();
        assert!(xml.contains("Test Pixel") && xml.contains("Fake iPhone"));
        let args = [
            "flow",
            "run",
            "checkout.yaml",
            "--device",
            "FAKE-ANDROID",
            "--rerun-failed",
            file.to_str().unwrap(),
            "--json",
            "--after-reset",
        ];
        listing(&android, false);
        assert_ne!(world.tether(&args[..8]).code, 0);
        let mut wrong = args;
        wrong[4] = "FAKE-IPHONE";
        assert_ne!(world.tether(&wrong).code, 0);
        std::fs::write(
            world.folder().join("checkout.yaml"),
            format!("{CHECKOUT}\n"),
        )
        .unwrap();
        assert_ne!(world.tether(&args).code, 0);
        std::fs::write(world.folder().join("checkout.yaml"), CHECKOUT).unwrap();
        let replacement = allow();
        let [_, new_android, _] = fixture(&replacement);
        listing(&new_android, false);
        assert_ne!(replacement.tether(&args).code, 0);
        assert_eq!(taps(&new_android), 0);
        assert_eq!(counts(), (2, 2, 0));
        let archived = world.folder().join("archive");
        std::fs::create_dir(&archived).unwrap();
        let copy = archived.join("failure.json");
        std::fs::copy(&file, &copy).unwrap();
        let mut second = args;
        second[6] = copy.to_str().unwrap();
        let rerun = world.tether(&args);
        assert_eq!(rerun.code, 0, "{} {}", rerun.stdout, rerun.stderr);
        assert_eq!(rerun.json()["flows"][0]["device"], "Test Pixel");
        assert_eq!(
            rerun.json()["flows"][0]["steps"].as_array().unwrap().len(),
            4
        );
        assert_ne!(world.tether(&args).code, 0);
        listing(&android, false);
        assert_ne!(world.tether(&second).code, 0);
        assert_eq!(counts(), (2, 3, 0));
        assert_eq!(std::fs::read(file).unwrap(), saved);
        assert_eq!(other.tree_reads(), 0);
    }
}

struct AskEach;
#[async_trait]
impl ApprovalProvider for AskEach {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        if request.device_id.as_deref() == Some("FAKE-IPHONE") {
            ApprovalDecision::AllowOnce
        } else {
            ApprovalDecision::Deny
        }
    }
}

#[test]
fn each_device_checks_targets_and_approval_independently() {
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = Arc::new(AskEach)
    });
    let [ios, android, other] = fixture(&world);
    let file = world.folder().join("checkout.yaml");
    std::fs::write(
        &file,
        "steps: [{open_url: 'https://example.com'}, {invalid: true}]",
    )
    .unwrap();
    assert_ne!(world.tether(BOTH).code, 0);
    std::fs::write(file, "steps: [{open_url: 'https://example.com'}]").unwrap();
    for invalid in ["Nobody", "Fake iPhone", "FAKE-IPHONE"] {
        let mut args = BOTH.to_vec();
        args[7] = invalid;
        assert_ne!(world.tether(&args).code, 0);
    }
    assert!(ios.events().is_empty() && android.events().is_empty());
    let ran = world.tether(BOTH);
    assert_ne!(ran.code, 0);
    assert_eq!(
        ran.json()["flows"][0]["status"],
        "passed",
        "{} {}",
        ran.stdout,
        ran.stderr
    );
    assert_eq!(ran.json()["flows"][1]["problem"]["kind"], "environment");
    assert!(!ios.events().is_empty());
    assert!(android.events().is_empty() && other.events().is_empty());
}

#[test]
fn each_device_rejects_ambiguous_or_stopped_recipients_before_the_first_tap() {
    let world = allow();
    let [ios, android, other] = fixture(&world);
    listing(&ios, false);
    for state in [DeviceState::Booted, DeviceState::Shutdown] {
        let mut devices = sample_devices("fake");
        devices[1].state = state;
        devices[1].name = devices[0].name.clone();
        world.backend.set_devices(devices);
        let mut args = BOTH.to_vec();
        args[7] = if state == DeviceState::Booted {
            "Fake iPhone"
        } else {
            "FAKE-IPAD"
        };
        assert_ne!(world.tether(&args).code, 0);
        assert_eq!((taps(&ios), taps(&android), taps(&other)), (0, 0, 0));
    }
}

#[test]
fn install_pair_validates_both_before_either_and_asks_for_each_recipient() {
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = Arc::new(AskEach)
    });
    let [ios, android, other] = fixture(&world);
    let folder = world.folder();
    let app = folder.join("Notes.app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("Notes"), b"fixture").unwrap();
    std::fs::write(
        app.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
        <plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>com.example.Notes</string>
        <key>CFBundleExecutable</key><string>Notes</string>
        <key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
        </dict></plist>"#,
    )
    .unwrap();
    let mut archive = rawzip::ZipArchiveWriter::new(Vec::new());
    let entry = archive.new_file("AndroidManifest.xml");
    let (mut entry, config) = entry.start().unwrap();
    let mut writer = config.wrap(&mut entry);
    writer
        .write_all(&tether_hub_link::axml::manifest_for_tests(&[
            "com.example.notes",
        ]))
        .unwrap();
    let (_, descriptor) = writer.finish().unwrap();
    entry.finish(descriptor).unwrap();
    std::fs::write(folder.join("notes.apk"), archive.finish().unwrap()).unwrap();
    let args = [
        "install-pair",
        "Notes.app",
        "notes.apk",
        "--ios-device",
        "FAKE-IPHONE",
        "--ios-id",
        "com.example.Notes",
        "--android-device",
        "FAKE-ANDROID",
        "--android-id",
        "com.example.notes",
    ];
    for (index, wrong) in [
        (6, "wrong.app"),
        (10, "wrong.apk"),
        (4, "Fake iPhone"),
        (8, "FAKE-IPAD"),
        (8, "FAKE-IPHONE"),
    ] {
        let mut invalid = args;
        invalid[index] = wrong;
        assert_ne!(world.tether(&invalid).code, 0);
        assert!(
            ios.events().is_empty() && android.events().is_empty() && other.events().is_empty()
        );
    }
    let refused = world.tether(&args);
    assert_eq!(refused.code, 4, "{} {}", refused.stdout, refused.stderr);
    assert!(matches!(ios.events().as_slice(), [FakeEvent::Install(_)]));
    assert!(android.events().is_empty() && other.events().is_empty());
    let accepted = allow();
    let [phone, pixel, third] = fixture(&accepted);
    let mut both = args;
    let apk = folder.join("notes.apk");
    both[1] = app.to_str().unwrap();
    both[2] = apk.to_str().unwrap();
    let ran = accepted.tether(&both);
    assert_eq!(ran.code, 0, "{} {}", ran.stdout, ran.stderr);
    assert!(matches!(phone.events().as_slice(), [FakeEvent::Install(_)]));
    assert!(matches!(pixel.events().as_slice(), [FakeEvent::Install(_)]));
    assert!(third.events().is_empty());

    let replace = Arc::new(ReplaceDuringApproval::default());
    let interrupted = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = replace.clone()
    });
    let [phone, pixel, third] = fixture(&interrupted);
    assert!(replace.0.set(phone.clone()).is_ok());
    assert_ne!(interrupted.tether(&both).code, 0);
    assert!(phone.events().is_empty() && pixel.events().is_empty() && third.events().is_empty());
}

#[test]
fn same_host_replacement_cannot_take_the_failed_checkout() {
    let world = allow();
    let [ios, android, other] = fixture(&world);
    listing(&ios, false);
    listing(&android, true);
    let original = world.tether(BOTH).json();
    let file = world
        .folder()
        .join(original["flows"][1]["artifacts"].as_str().unwrap())
        .join("failure.json");
    listing(&android, false);
    android.set_emulator_generation("new-installation");
    let result = world.tether(&[
        "flow",
        "run",
        "checkout.yaml",
        "--device",
        "FAKE-ANDROID",
        "--after-reset",
        "--rerun-failed",
        file.to_str().unwrap(),
        "--json",
    ]);
    assert_ne!(result.code, 0);
    assert_eq!((taps(&ios), taps(&android), taps(&other)), (1, 1, 0));
}

#[derive(Default)]
struct IdenticalNames(std::sync::Mutex<Vec<(String, String)>>);
#[async_trait]
impl ApprovalProvider for IdenticalNames {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        let id = request.device_id.unwrap();
        let allow = request.title.contains("FAKE-IPAD");
        self.0.lock().unwrap().push((id, request.title));
        if allow {
            ApprovalDecision::AllowOnce
        } else {
            ApprovalDecision::Deny
        }
    }
}

#[test]
fn approval_identifies_exactly_one_of_two_identically_named_devices() {
    let prompts = Arc::new(IdenticalNames::default());
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = prompts.clone()
    });
    let mut devices = sample_devices("fake");
    devices[1].state = DeviceState::Booted;
    for device in &mut devices[..2] {
        device.name = "Same Name".into();
    }
    world.backend.set_devices(devices);
    std::fs::write(
        world.folder().join("checkout.yaml"),
        "app_id: com.example.Notes\nsteps: [clear_state]",
    )
    .unwrap();
    let mut args = BOTH.to_vec();
    args[7] = "FAKE-IPAD";
    let result = world.tether(&args).json();
    let seen = prompts.0.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (id, title) in seen.iter() {
        assert!(title.contains("Same Name") && title.contains(id), "{title}");
    }
    assert_eq!(result["flows"][0]["status"], "failed");
    assert_eq!(result["flows"][1]["status"], "passed");
    assert!(world.events().is_empty());
    assert_eq!(
        world.backend.fake_session("FAKE-IPAD").unwrap().events(),
        [FakeEvent::ClearAppData("com.example.Notes".into())]
    );
}

#[derive(Default)]
struct ReplaceDuringApproval(std::sync::OnceLock<Arc<FakeSession>>);
#[async_trait]
impl ApprovalProvider for ReplaceDuringApproval {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        if request.device_id.as_deref() == Some("FAKE-IPHONE") {
            self.0
                .get()
                .unwrap()
                .set_emulator_generation("different-device");
        }
        ApprovalDecision::AllowOnce
    }
}

#[test]
fn a_replacement_cannot_inherit_approval_for_clear_state() {
    let replace = Arc::new(ReplaceDuringApproval::default());
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = replace.clone()
    });
    let [ios, android, other] = fixture(&world);
    assert!(replace.0.set(ios.clone()).is_ok());
    std::fs::write(
        world.folder().join("checkout.yaml"),
        "app_id: com.example.Notes\nsteps: [clear_state, launch]",
    )
    .unwrap();
    let ran = world.tether(BOTH);
    assert_ne!(ran.code, 0);
    assert!(ios.events().is_empty() && other.events().is_empty());
    assert!(!android.events().is_empty());
}

#[derive(Default)]
struct ReplaceNamedGuest {
    target: std::sync::OnceLock<Arc<FakeSession>>,
    titles: std::sync::Mutex<Vec<String>>,
}

#[async_trait]
impl ApprovalProvider for ReplaceNamedGuest {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        assert_eq!(request.device_id.as_deref(), Some("FAKE-IPHONE"));
        self.titles.lock().unwrap().push(request.title);
        self.target.get().unwrap().set_emulator_generation("new");
        ApprovalDecision::AllowOnce
    }
}

#[test]
fn approval_for_an_install_or_uninstall_cannot_follow_a_reused_id_even_in_a_batch() {
    let folder = tempfile::tempdir().unwrap();
    let app = folder.path().join("Fixture.app");
    std::fs::create_dir(&app).unwrap();
    for (tool, args) in [
        ("install_app", json!({"path":app})),
        ("uninstall_app", json!({"bundle_id":"com.example.Notes"})),
    ] {
        for batch in [false, true] {
            let replace = Arc::new(ReplaceNamedGuest::default());
            let world = World::start_with(ApprovalDecision::Deny, |host| {
                host.approvals = replace.clone()
            });
            let mut devices = sample_devices("fake");
            devices[1].state = DeviceState::Booted;
            devices[1].name = devices[0].name.clone();
            world.backend.set_devices(devices);
            let original = world.backend.fake_session("FAKE-IPHONE").unwrap();
            assert!(replace.target.set(original.clone()).is_ok());
            let (name, arguments) = if batch {
                ("batch", json!({"steps":[{"tool":tool,"arguments":args}]}))
            } else {
                (tool, args.clone())
            };
            let result = world.tether(&[
                "call",
                name,
                "--device",
                "FAKE-IPHONE",
                "--args",
                &arguments.to_string(),
            ]);
            let titles = replace.titles.lock().unwrap();
            assert_eq!(
                titles.len(),
                1,
                "{name} {tool}: {} {}",
                result.stdout,
                result.stderr
            );
            assert!(titles[0].contains("FAKE-IPHONE"), "{}", titles[0]);
            assert_ne!(result.code, 0, "{name} {tool}");
            assert!(original.events().is_empty(), "{name} {tool}");
            assert!(
                world
                    .backend
                    .fake_session("FAKE-IPAD")
                    .unwrap()
                    .events()
                    .is_empty()
            );
        }
    }
}

#[test]
fn an_approval_must_not_erase_a_replacement_even_if_the_selected_device_was_off() {
    let replace = Arc::new(ReplaceNamedGuest::default());
    let world = World::start_with(ApprovalDecision::Deny, |host| {
        host.approvals = replace.clone()
    });
    let mut devices = sample_devices("fake");
    devices[0].state = DeviceState::Shutdown;
    devices[1].name = devices[0].name.clone();
    world.backend.set_devices(devices);
    let original = world.backend.fake_session("FAKE-IPHONE").unwrap();
    assert!(replace.target.set(original).is_ok());
    let result = world.tether(&["call", "erase_device", "--device", "FAKE-IPHONE"]);
    let titles = replace.titles.lock().unwrap();
    assert_eq!(titles.len(), 1, "{}", result.stderr);
    assert!(titles[0].contains("FAKE-IPHONE"));
    assert_ne!(result.code, 0);
    assert!(world.backend.wiped().is_empty());
    assert!(world.backend.power().is_empty());
}
