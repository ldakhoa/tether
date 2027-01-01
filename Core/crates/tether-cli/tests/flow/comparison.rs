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
    let page = |label: &str, id: &str| {
        UiElement::new("Application", Rect::new(0., 0., 402., 874.)).children(vec![
            UiElement::new("Button", Rect::new(20., 200., 200., 60.))
                .identifier(id)
                .label(label),
        ])
    };
    session.set_ui_tree(page("Reserve", "reserve"));
    session.set_tree_after_tap(page(
        if reject { "Try again" } else { "View trip" },
        "outcome_action",
    ));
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
        let rerun = world.tether(&args);
        assert_eq!(rerun.code, 0, "{} {}", rerun.stdout, rerun.stderr);
        assert_eq!(rerun.json()["flows"][0]["device"], "Test Pixel");
        assert_eq!(
            rerun.json()["flows"][0]["steps"].as_array().unwrap().len(),
            4
        );
        assert_ne!(world.tether(&args).code, 0);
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
