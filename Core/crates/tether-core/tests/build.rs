//! Build & Run against a stub `xcodebuild`, and (with `TETHER_BUILD_TESTS=1`) a real one.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use serde_json::json;
use tether_core::build::{BuildEvent, BuildRequest, BuildStep, XcodeBuilder};
use tether_core::device::with_cancellation;
use tether_core::device_holds::DeviceHolds;
use tether_core::host::ApprovalDecision;
use tether_core::testing::{FakeEvent, sample_devices};
use tether_core::tools::ToolFailure;
use tokio_util::sync::CancellationToken;

struct Stub {
    folder: PathBuf,
    project: PathBuf,
    xcodebuild: PathBuf,
    calls: PathBuf,
    fail: PathBuf,
    slow: PathBuf,
    pause: PathBuf,
    pid: PathBuf,
}

/// A fake `xcodebuild` that answers `-list`, `build` and `-showBuildSettings` for a project
/// named Notes, records its arguments, and fails, hangs or builds for over a second when asked to
/// by marker files.
fn stub() -> Stub {
    let folder = tether_scratch::folder("build");
    let project = folder.join("Notes");
    std::fs::create_dir_all(project.join("Notes.xcodeproj")).unwrap();
    let products = folder.join("Products");
    let app = products.join("Notes.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.example.Notes.plist</string></dict></plist>"#,
    )
    .unwrap();
    let s = Stub {
        xcodebuild: folder.join("xcodebuild"),
        calls: folder.join("calls.txt"),
        fail: folder.join("fail"),
        slow: folder.join("slow"),
        pause: folder.join("pause"),
        pid: folder.join("pid"),
        project,
        folder,
    };
    let script = format!(
        r#"#!/bin/sh
echo "$*" >> '{calls}'
case " $* " in
  *" -list "*)
    echo 'Command line invocation: noise before the JSON'
    echo '{{"project":{{"name":"Notes","schemes":["Notes","NotesTests"],"targets":["Notes"]}}}}' ;;
  *" -showBuildSettings "*)
    echo '[{{"target":"NotesTests","buildSettings":{{"WRAPPER_EXTENSION":"xctest"}}}},{{"target":"Notes","buildSettings":{{"WRAPPER_EXTENSION":"app","TARGET_BUILD_DIR":"{products}","FULL_PRODUCT_NAME":"Notes.app","PRODUCT_BUNDLE_IDENTIFIER":"com.example.Notes"}}}}]' ;;
  *" build "*)
    echo "CompileSwift normal arm64 ContentView.swift"
    if [ -f '{slow}' ]; then sleep 30 & echo $! > '{pid}'; wait; fi
    if [ -f '{pause}' ]; then sleep 1.2; fi
    if [ -f '{fail}' ]; then
      echo "/src/Notes/ContentView.swift:12:5: error: cannot find 'titel' in scope" >&2
      echo "/src/Notes/ContentView.swift:12:5: error: cannot find 'titel' in scope"
      echo "/src/Notes/Model.swift:3:1: warning: unused variable"
      echo "** BUILD FAILED **"
      exit 65
    fi
    echo "** BUILD SUCCEEDED **" ;;
esac
"#,
        calls = s.calls.display(),
        products = products.display(),
        slow = s.slow.display(),
        pause = s.pause.display(),
        pid = s.pid.display(),
        fail = s.fail.display(),
    );
    std::fs::write(&s.xcodebuild, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&s.xcodebuild, std::fs::Permissions::from_mode(0o755)).unwrap();
    s
}

fn harness(stub: &Stub, script: Vec<Option<ApprovalDecision>>) -> Harness {
    let xcodebuild = stub.xcodebuild.clone();
    let derived = stub.folder.join("Derived");
    Harness::with(script, move |host| {
        host.builder = XcodeBuilder {
            xcodebuild,
            derived_data_root: derived,
        };
    })
}

#[tokio::test]
async fn builds_installs_and_launches() {
    let stub = stub();
    let h = harness(&stub, vec![Some(ApprovalDecision::AllowOnce)]);
    let text = h
        .text("build_and_run", json!({"project": stub.project}))
        .await;
    assert!(
        text.starts_with(
            "Built Notes and launched com.example.Notes.plist (pid 4242) on Fake iPhone in "
        ),
        "{text}"
    );
    assert_eq!(
        h.approvals.asked_titles(),
        vec!["Build and run Notes on Fake iPhone?"]
    );

    let events = h.phone().events();
    let app = stub.folder.join("Products/Notes.app");
    assert_eq!(
        events,
        vec![
            FakeEvent::Terminate("com.example.Notes.plist".into()),
            FakeEvent::Install(app),
            FakeEvent::Launch("com.example.Notes.plist".into()),
        ]
    );
    let calls = std::fs::read_to_string(&stub.calls).unwrap();
    let build = calls.lines().find(|l| l.ends_with(" build")).unwrap();
    assert!(
        build.contains(
            "-scheme Notes -configuration Debug -destination platform=iOS Simulator,id=FAKE-IPHONE"
        ),
        "{build}"
    );
    assert!(
        build.contains(&format!(
            "-derivedDataPath {}",
            stub.folder.join("Derived/Notes-").display()
        )),
        "{build}"
    );

    // The feed showed the steps while it ran.
    let lines: Vec<String> = h
        .feed
        .activities
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.summary.clone())
        .collect();
    assert!(
        lines.contains(&"Build and run: building".to_owned()),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"Build and run: launching".to_owned()),
        "{lines:?}"
    );

    let schemes = h
        .text(
            "list_schemes",
            json!({"project": stub.project.join("Notes.xcodeproj")}),
        )
        .await;
    assert_eq!(schemes, "Notes\nNotesTests");
}

#[tokio::test]
async fn running_it_again_quits_the_running_copy_first_and_every_step_shows() {
    let stub = stub();
    let h = harness(
        &stub,
        vec![
            Some(ApprovalDecision::AllowOnce),
            Some(ApprovalDecision::AllowOnce),
        ],
    );
    for _ in 0..2 {
        h.text("build_and_run", json!({"project": stub.project}))
            .await;
    }
    // The copy the first run launched is in the foreground when the second run starts, and
    // that run quits it, installs again and launches again.
    let app = stub.folder.join("Products/Notes.app");
    let bundle = "com.example.Notes.plist".to_owned();
    let run = vec![
        FakeEvent::Terminate(bundle.clone()),
        FakeEvent::Install(app),
        FakeEvent::Launch(bundle.clone()),
    ];
    assert_eq!(h.phone().events(), [run.clone(), run].concat());

    // The activity list shows every step, in order, for each run.
    let steps: Vec<String> = h
        .feed
        .activities
        .lock()
        .unwrap()
        .iter()
        .map(|a| a.summary.clone())
        .filter(|line| line.starts_with("Build and run: "))
        .collect();
    let one_run = [
        "Build and run: opening the project",
        "Build and run: building",
        "Build and run: installing",
        "Build and run: launching",
    ];
    let mut unique = steps.clone();
    unique.dedup();
    for step in one_run {
        assert_eq!(
            steps.iter().filter(|line| line.as_str() == step).count(),
            2,
            "{step}: {steps:?}"
        );
    }
    let at = |step: &str| unique.iter().position(|line| line == step).unwrap();
    assert!(at(one_run[1]) < at(one_run[2]) && at(one_run[2]) < at(one_run[3]));
}

#[tokio::test]
async fn a_failed_build_reports_the_step_and_the_errors() {
    let stub = stub();
    std::fs::write(&stub.fail, b"").unwrap();
    let h = harness(&stub, vec![Some(ApprovalDecision::AllowForSession)]);
    let failure = h
        .call(
            "build_and_run",
            json!({"project": stub.project, "scheme": "Notes"}),
        )
        .await
        .unwrap_err();
    let ToolFailure::Failed(text) = failure else {
        panic!("{failure:?}")
    };
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some("Build and run failed while building. The build of Notes failed with 1 error:")
    );
    assert_eq!(
        lines.next(),
        Some("/src/Notes/ContentView.swift:12:5: error: cannot find 'titel' in scope")
    );
    assert!(lines.next().unwrap().starts_with("Full build log: "));
    assert!(h.phone().events().is_empty());

    let unknown = h
        .call(
            "build_and_run",
            json!({"project": stub.project, "scheme": "Nope"}),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(unknown, ToolFailure::Failed(ref m) if m.starts_with("Build and run failed while opening the project.")),
        "{unknown:?}"
    );
}

/// Admit all checks through approval. The fake builder creates its call log when it
/// starts, after which the person holds the device.
struct TakenDuringTheBuild(PathBuf);

#[async_trait::async_trait]
impl DeviceHolds for TakenDuringTheBuild {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        if self.0.exists() {
            Err("Fake iPhone is in use by Someone.".into())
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

/// A build that failed read nothing from the device, so its errors still reach the agent when a
/// person took the device during a build of over a second.
#[tokio::test]
async fn a_failed_build_still_reports_its_errors_after_a_takeover() {
    for batch in [false, true] {
        let stub = stub();
        std::fs::write(&stub.fail, b"").unwrap();
        std::fs::write(&stub.pause, b"").unwrap();
        let holds = Arc::new(TakenDuringTheBuild(stub.calls.clone()));
        let xcodebuild = stub.xcodebuild.clone();
        let derived = stub.folder.join("Derived");
        let h = Harness::with(vec![Some(ApprovalDecision::AllowForSession)], move |host| {
            host.builder = XcodeBuilder {
                xcodebuild,
                derived_data_root: derived,
            };
            host.holds = Some(holds);
        });
        h.session.keep_to_device_holds();
        let args = json!({"project":stub.project,"scheme":"Notes"});
        let expected =
            "Build and run failed while building. The build of Notes failed with 1 error:";
        if batch {
            let output = h
                .call(
                    "batch",
                    json!({"steps":[{"tool":"build_and_run","arguments":args}]}),
                )
                .await
                .unwrap();
            let text = output.joined_text();
            assert!(output.is_error, "{text}");
            assert!(
                text.starts_with(&format!(
                    "Stopped at step 1 of 1 (build_and_run): {expected}"
                )),
                "{text}"
            );
        } else {
            let failure = h.call("build_and_run", args).await.unwrap_err();
            let ToolFailure::Failed(text) = failure else {
                panic!("{failure:?}")
            };
            assert!(text.starts_with(expected), "{text}");
        }
        let calls = std::fs::read_to_string(&stub.calls).unwrap();
        assert_eq!(
            calls
                .split_whitespace()
                .filter(|arg| *arg == "build")
                .count(),
            1
        );
        assert!(h.phone().events().is_empty());
    }
}

#[tokio::test]
async fn cancelling_kills_the_build() {
    // Apps that handle signals with Dispatch ignore SIGTERM, and children inherit that.
    // SAFETY: changes this test binary's SIGTERM disposition; no test here relies on it.
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
    let stub = stub();
    std::fs::write(&stub.slow, b"").unwrap();
    let builder = XcodeBuilder {
        xcodebuild: stub.xcodebuild.clone(),
        derived_data_root: stub.folder.join("Derived"),
    };
    let device = sample_devices("fake").remove(0);
    let request = BuildRequest {
        project: stub.project.clone(),
        scheme: None,
        configuration: "Debug".into(),
    };
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let observer = move |event: BuildEvent| seen.lock().unwrap().push(event);
    let token = CancellationToken::new();
    let build = async {
        tokio::select! {
            result = with_cancellation(token.clone(), builder.build(&request, &device, &observer)) => Some(result),
            _ = token.cancelled() => None,
        }
    };
    let compile = BuildEvent::Log("CompileSwift normal arm64 ContentView.swift".into());
    let cancel = async {
        // The shell writes the PID after echoing the log, but the async
        // reader may not have delivered that line yet. Cancellation drops
        // the reader. Exercise cancellation after both events are observable.
        eventually(|| {
            std::fs::read_to_string(&stub.pid)
                .is_ok_and(|pid| pid.trim().parse::<i32>().is_ok_and(|pid| pid > 0))
                && steps.lock().unwrap().contains(&compile)
        })
        .await;
        token.cancel();
    };
    let (result, ()) = tokio::join!(build, cancel);
    assert!(result.is_none());
    let pid: i32 = std::fs::read_to_string(&stub.pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // The whole process group went, the grandchild `sleep` included.
    let gone = || unsafe { libc::kill(pid, 0) } != 0;
    for _ in 0..100 {
        if gone() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(), "sleep {pid} is still running");
    let steps = steps.lock().unwrap();
    assert!(steps.contains(&BuildEvent::Step(BuildStep::Building)));
    assert!(steps.contains(&compile));
}

/// Builds a real fixture app for the simulator. Opt in with `TETHER_BUILD_TESTS=1`; it needs
/// Xcode and tuist, and takes a minute. Nothing is installed or launched on a real simulator.
#[tokio::test]
async fn builds_a_real_fixture_app() {
    if std::env::var("TETHER_BUILD_TESTS").as_deref() != Ok("1") {
        return;
    }
    let folder = tether_scratch::folder("fixture");
    write_fixture(&folder);
    let tuist = std::env::var("TUIST").unwrap_or_else(|_| "/usr/local/bin/tuist".into());
    let generated = std::process::Command::new(&tuist)
        .args(["generate", "--no-open"])
        .current_dir(&folder)
        .status()
        .expect("tuist runs");
    assert!(generated.success());

    let builder = XcodeBuilder::new(&folder);
    let schemes = builder.schemes(&folder).await.unwrap();
    assert!(schemes.contains(&"Fixture".to_owned()), "{schemes:?}");
    // Any simulator id works for building with a generic-enough destination; use a real one.
    let simulator = first_simulator_id().expect("an iOS simulator exists");
    let mut device = sample_devices("fake").remove(0);
    device.id = simulator;
    let request = BuildRequest {
        project: folder.clone(),
        scheme: None,
        configuration: "Debug".into(),
    };
    let product = builder
        .build(&request, &device, &|_: BuildEvent| {})
        .await
        .unwrap_or_else(|f| panic!("{}", f.report()));
    assert_eq!(product.scheme, "Fixture");
    assert_eq!(product.bundle_id, "dev.example.Fixture");
    assert!(product.app.join("Info.plist").exists());

    // Break it and read the errors back.
    std::fs::write(
        folder.join("Sources/App.swift"),
        "import SwiftUI\nlet broken: Int = \"text\"\n",
    )
    .unwrap();
    let failure = builder
        .build(&request, &device, &|_: BuildEvent| {})
        .await
        .unwrap_err();
    assert_eq!(failure.step, BuildStep::Building);
    assert!(
        failure.details.iter().any(|d| d.contains("error:")),
        "{}",
        failure.report()
    );
}

fn write_fixture(folder: &Path) {
    std::fs::create_dir_all(folder.join("Sources")).unwrap();
    std::fs::write(
        folder.join("Tuist.swift"),
        "import ProjectDescription\nlet tuist = Tuist()\n",
    )
    .unwrap();
    std::fs::write(
        folder.join("Project.swift"),
        r#"import ProjectDescription
let project = Project(
    name: "Fixture",
    targets: [
        .target(
            name: "Fixture",
            destinations: .iOS,
            product: .app,
            bundleId: "dev.example.Fixture",
            deploymentTargets: .iOS("17.0"),
            infoPlist: .extendingDefault(with: ["UILaunchScreen": [:]]),
            sources: ["Sources/**"]
        ),
    ]
)
"#,
    )
    .unwrap();
    std::fs::write(
        folder.join("Sources/App.swift"),
        "import SwiftUI\n@main struct FixtureApp: App { var body: some Scene { WindowGroup { Text(\"Hi\") } } }\n",
    )
    .unwrap();
}

fn first_simulator_id() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    // The newest iOS runtime: "com.apple.CoreSimulator.SimRuntime.iOS-26-3" → [26, 3].
    let version = |runtime: &str| -> Vec<u32> {
        runtime
            .rsplit("iOS-")
            .next()
            .unwrap_or("")
            .split('-')
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    let mut runtimes: Vec<(&String, &serde_json::Value)> = json["devices"]
        .as_object()?
        .iter()
        .filter(|(runtime, _)| runtime.contains("SimRuntime.iOS-"))
        .collect();
    runtimes.sort_by_key(|(runtime, _)| std::cmp::Reverse(version(runtime)));
    runtimes.into_iter().find_map(|(_, devices)| {
        devices
            .as_array()?
            .iter()
            .find(|d| d["name"].as_str().is_some_and(|n| n.contains("iPhone")))?["udid"]
            .as_str()
            .map(str::to_owned)
    })
}
