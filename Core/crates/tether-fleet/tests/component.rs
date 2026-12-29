//! `tether-fleet component` as a person runs it, with a stand-in Android SDK that the same
//! environment variables name as a real one.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{BufRead, BufReader};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;
use tether_components::testing::StandIns;

struct Mac {
    root: tempfile::TempDir,
    tools: StandIns,
}

impl Mac {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let tools = StandIns::new(root.path());
        Self { root, tools }
    }

    fn command(&self, words: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
        command
            .env_clear()
            .env("HOME", self.root.path())
            .env("ANDROID_HOME", self.tools.folder().join("sdk"))
            .env("JAVA_HOME", self.tools.folder().join("java"))
            .env("ANDROID_AVD_HOME", self.tools.folder().join("avd"))
            // No Xcode: this test must not look at the machine's runtimes.
            .env("DEVELOPER_DIR", self.root.path().join("no-xcode"))
            .env("TETHER_HUB_API_TOKEN", "private-token")
            .arg("component")
            .args(words.split_whitespace())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, words: &str) -> (i32, String, String) {
        let Output {
            status,
            stdout,
            stderr,
        } = self.command(words).output().unwrap();
        (
            status.code().unwrap(),
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }
}

#[test]
fn an_image_is_installed_shown_and_removed() {
    let mac = Mac::new();
    mac.tools.ask_licence("android-sdk-license");
    let (code, out, error) = mac.run("install android 35 --json");
    // One object on standard error, as every fleet command fails.
    let problem: Value = serde_json::from_str(&error).unwrap();
    assert_eq!((code, out.as_str()), (10, ""));
    assert_eq!(problem["exitStatus"], 10);
    // The installer had begun when it asked about the license.
    assert_eq!(problem["result"], "failed");
    assert_eq!(problem["code"], "licence_not_accepted");
    assert_eq!(problem["licence"], "android-sdk-license");
    assert_eq!(problem["retryable"], false);

    let (code, out, progress) = mac.run("install android 35 --accept-android-licenses");
    assert_eq!(code, 0, "{progress}");
    assert_eq!(
        out,
        "Android 35 (google_apis) is installed. Accepted: android-sdk-license.\n"
    );
    assert!(progress.contains("Installing, 35%"), "{progress}");
    let (code, out, _) = mac.run("install android 35 --json");
    let there: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, &there["outcome"]), (0, &"already_installed".into()));

    let (code, out, _) = mac.run("list --platform android --json");
    let list: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(code, 0);
    let row = &list["components"][0];
    assert_eq!(
        (&row["version"], &row["state"]),
        (&"35".into(), &"installed".into())
    );
    assert!(row["installed_at"].is_u64());
    let (_, text, _) = mac.run("list --platform android");
    assert!(text.contains("installed by Tether on 20"), "{text}");
    assert!(!text.contains(mac.root.path().to_str().unwrap()));

    let (code, _, error) = mac.run("remove android 35");
    assert_eq!(code, 2);
    assert!(error.contains("--yes") && error.contains("--dry-run"));
    assert_eq!(mac.run("remove android 35 --dry-run").0, 0);
    mac.tools.emulator(None, "Phone", 35);
    let (code, _, error) = mac.run("remove android 35 --yes");
    assert_eq!(code, 10);
    assert!(error.contains("Code: component_in_use"), "{error}");
    std::fs::remove_dir_all(mac.tools.folder().join("avd/Phone.avd")).unwrap();
    let (code, out, error) = mac.run("remove android 35 --yes");
    assert_eq!(code, 0, "{error}");
    assert!(out.contains("is removed"));
}

#[test]
fn wrong_words_are_refused_before_anything_runs() {
    let mac = Mac::new();
    for words in [
        "",
        "update",
        "install",
        "install android",
        "install android 35;x",
        "install android ../35",
        "install android 35 --tag x",
        "install android 35 --channel=3",
        "install android 35 --timeout 1m",
        "install android 35 --yes",
        "install ios 26.0 --tag default",
        "install ios 26.0 --accept-android-licenses",
        "install ios latest",
        "install watchos 11.0",
        "remove android 35 --timeout 10m",
        "list --tag default",
        "list ios",
        "list --json=1",
    ] {
        let (code, out, _) = mac.run(words);
        assert_eq!((code, out.as_str()), (2, ""), "{words}");
    }
    assert!(mac.tools.calls().is_empty());
    // The Android SDK answers, Xcode is not there: what is known, and what is missing.
    let (code, _, error) = mac.run("list --platform ios --json");
    let missing: Value = serde_json::from_str(&error).unwrap();
    assert_eq!((code, &missing["code"]), (10, &"tools_missing".into()));
    assert_eq!(missing["unavailable"][0]["platform"], "ios");
}

#[test]
fn a_signal_stops_the_installer_first() {
    let mac = Mac::new();
    mac.tools.mode("slow");
    let child = mac
        .command("install android 35 --json")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    mac.tools.wait_for_call("sdkmanager");
    let pid = Pid::from_raw(child.id().try_into().unwrap()).unwrap();
    kill_process(pid, Signal::TERM).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    let answer: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(answer["code"], "component_stopped");
    assert_eq!(answer["result"], "failed");
    let list: Value = serde_json::from_str(&mac.run("list --platform android --json").1).unwrap();
    assert!(
        list["components"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["state"] != "installed")
    );
}

#[test]
fn two_requests_for_one_image_share_one_approved_installation() {
    let mac = Mac::new();
    let (code, empty, _) = mac.run("list --platform android --json");
    assert_eq!(code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&empty).unwrap()["components"],
        serde_json::json!([])
    );
    assert_eq!(mac.run("list --platform ios --json").0, 10);
    mac.tools.mode("slow");
    mac.tools.ask_licence("android-sdk-license");
    let first = mac
        .command("install android 35 --accept-android-licenses --json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    mac.tools.wait_for_call("sdkmanager");
    let mut second = mac
        .command("install android 35")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Wait for the second process to join. A later call after installation
    // would also succeed without proving that concurrent requests share work.
    let progress = second.stderr.take().unwrap();
    let (sent, seen) = std::sync::mpsc::channel();
    let read = std::thread::spawn(move || {
        for line in BufReader::new(progress).lines() {
            if line.unwrap().contains("Already being installed") {
                let _ = sent.send(());
            }
        }
    });
    let joined = seen.recv_timeout(Duration::from_secs(15));
    mac.tools.go();
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    read.join().unwrap();
    joined.expect("the second request did not report joining");
    assert!(first.status.success() && second.status.success());
    let done: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(done["outcome"], "installed");
    assert!(String::from_utf8_lossy(&second.stdout).contains("by another request"));
    assert_eq!(mac.tools.changes().len(), 1);
    let (code, result, _) = mac.run("install android 35 --json");
    assert_eq!(code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap()["outcome"],
        "already_installed"
    );
    assert_eq!(mac.tools.changes().len(), 1);
    let (code, inventory, _) = mac.run("list --json");
    assert_eq!(code, 0);
    let list: Value = serde_json::from_str(&inventory).unwrap();
    assert_eq!(list["components"][0]["version"], "35");
    assert_eq!(list["unavailable"][0]["platform"], "ios");
    assert_eq!(mac.run("remove android 35 --yes").0, 0);
}
