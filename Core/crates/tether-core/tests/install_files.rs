//! `install_app` per device kind: an .apk on Android, a .app or .ipa on Apple devices, and one
//! sentence, before anyone is asked, when the file is the wrong kind for the device.

mod common;

use std::path::PathBuf;

use common::*;
use serde_json::json;
use tether_core::host::ApprovalDecision;
use tether_core::model::*;
use tether_core::testing::FakeEvent;
use tether_core::tools::ToolFailure;
use tether_core::tools::catalog::Tool;

/// The sample devices plus a booted Android emulator.
fn with_android(h: &Harness) {
    let mut devices = tether_core::testing::sample_devices("fake");
    let mut android = devices[0].clone();
    android.id = "FAKE-ANDROID".into();
    android.name = "Fake Pixel".into();
    android.kind = DeviceKind::Emulator;
    android.platform = DevicePlatform::Android;
    android.os_version = "16".into();
    android.model_name = "Pixel 9".into();
    devices.push(android);
    h.backend.set_devices(devices);
}

fn file(name: &str) -> PathBuf {
    let folder = tether_scratch::folder("install-files");
    let path = folder.join(name);
    if name.ends_with(".app") {
        std::fs::create_dir_all(&path).unwrap();
    } else {
        std::fs::write(&path, b"x").unwrap();
    }
    path
}

fn failure(result: Result<tether_core::tools::ToolOutput, ToolFailure>) -> String {
    match result {
        Err(failure) => failure.to_string(),
        Ok(output) => panic!("expected a failure, got {}", output.joined_text()),
    }
}

#[tokio::test]
async fn an_apk_installs_on_an_android_emulator_after_approval() {
    let h = Harness::new(vec![Some(ApprovalDecision::AllowOnce)]);
    with_android(&h);
    let apk = file("TetherTestApp.apk");
    let text = h
        .text(
            "install_app",
            json!({"device": "FAKE-ANDROID", "path": apk}),
        )
        .await;
    assert_eq!(text, "Installed TetherTestApp.apk on Fake Pixel.");
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Install TetherTestApp.apk on Fake Pixel?"]
    );
    let session = h.backend.fake_session("FAKE-ANDROID").unwrap();
    assert_eq!(session.events(), vec![FakeEvent::Install(apk)]);
}

#[tokio::test]
async fn the_wrong_kind_of_file_is_refused_in_one_sentence_before_asking() {
    let h = Harness::new(vec![]);
    with_android(&h);
    let cases = [
        (
            "FAKE-ANDROID",
            "Notes.ipa",
            "Notes.ipa is an .ipa, which is for Apple devices, and Fake Pixel is an Android emulator: install an .apk instead.",
        ),
        (
            "FAKE-ANDROID",
            "Notes.app",
            "Notes.app is a .app bundle, which is for Apple devices, and Fake Pixel is an Android emulator: install an .apk instead.",
        ),
        (
            "FAKE-ANDROID",
            "notes.zip",
            "notes.zip is not an .apk, and Fake Pixel is an Android emulator: install an .apk instead.",
        ),
        (
            "FAKE-IPHONE",
            "Notes.apk",
            "Notes.apk is an .apk, which is for Android devices, and Fake iPhone is a simulator: install a .app bundle or an .ipa instead.",
        ),
        (
            "FAKE-PHONE",
            "Notes.APK",
            "Notes.APK is an .apk, which is for Android devices, and Fake Phone is an Apple device: install a .app bundle or an .ipa instead.",
        ),
    ];
    for (device, name, expected) in cases {
        let path = file(name);
        let message = failure(
            h.call("install_app", json!({"device": device, "path": path}))
                .await,
        );
        assert_eq!(message, expected);
        assert!(!message.contains('\n'), "one sentence: {message}");
    }
    // Nobody was asked and nothing was installed anywhere.
    assert!(h.approvals.asked_titles().is_empty());
    for id in ["FAKE-ANDROID", "FAKE-IPHONE"] {
        let events = h.backend.fake_session(id).unwrap().events();
        assert!(
            !events.iter().any(|e| matches!(e, FakeEvent::Install(_))),
            "{id}: {events:?}"
        );
    }
}

#[tokio::test]
async fn an_app_and_an_ipa_still_install_on_apple_devices() {
    let h = Harness::new(vec![
        Some(ApprovalDecision::AllowOnce),
        Some(ApprovalDecision::AllowOnce),
    ]);
    for name in ["Notes.app", "Notes.ipa"] {
        let path = file(name);
        let text = h.text("install_app", json!({"path": path})).await;
        assert_eq!(text, format!("Installed {name} on Fake iPhone."));
    }
}

#[test]
fn the_description_and_schema_name_the_apk() {
    let description = Tool::InstallApp.description();
    for needle in [".app", ".ipa", ".apk", "Android", "launch_app"] {
        assert!(description.contains(needle), "{needle}: {description}");
    }
    let schema = Tool::InstallApp.input_schema();
    let path = schema["properties"]["path"]["description"]
        .as_str()
        .unwrap();
    for needle in [".app", ".ipa", ".apk"] {
        assert!(path.contains(needle), "{needle}: {path}");
    }
}
