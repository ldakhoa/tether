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

// MARK: What runs beside a repeated build

/// A fake `xcodebuild` for a project that has been built before. Every call writes `<call>.pid`
/// when it starts, then runs the shell file `on-<call>` when a test wrote one. `product` names
/// the app that reading the settings answers with.
struct Repeated {
    folder: PathBuf,
    builder: XcodeBuilder,
    request: BuildRequest,
    device: tether_core::model::DeviceDescriptor,
}

const PROJECT: &str = "Notes.xcodeproj/project.pbxproj";
const SCHEME: &str = "Notes.xcodeproj/xcshareddata/xcschemes/Notes.xcscheme";

/// Waits, for five seconds at most, until the file `$1` exists.
const WAIT_FOR: &str = r#"wait_for() { n=0; while [ ! -s "$1" ]; do n=$((n+1)); [ $n -gt 500 ] && return 1; sleep 0.01; done; }"#;

impl Repeated {
    fn new() -> Self {
        let folder = tether_scratch::folder("build-again");
        let project = folder.join("Notes");
        for name in ["Old", "New"] {
            let app = folder.join(format!("{name}.app"));
            std::fs::create_dir_all(&app).unwrap();
            std::fs::write(
                app.join("Info.plist"),
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.example.{name}</string></dict></plist>"#
                ),
            )
            .unwrap();
        }
        std::fs::write(folder.join("product"), "Old").unwrap();
        let scheme = project.join(SCHEME);
        std::fs::create_dir_all(scheme.parent().unwrap()).unwrap();
        std::fs::write(scheme, "<Scheme><BuildAction/></Scheme>").unwrap();
        std::fs::write(project.join(PROJECT), "// !$*UTF8*$!").unwrap();
        let xcodebuild = folder.join("xcodebuild");
        let script = format!(
            r#"#!/bin/sh
cd '{folder}'
{WAIT_FOR}
case " $* " in
  *" -list "*) call=list ;;
  *" -showBuildSettings "*) call=settings ;;
  *) call=build ;;
esac
echo "$call" >> calls
echo $$ > $call.pid
if [ -f on-$call ]; then . ./on-$call; fi
case $call in
  list) echo '{{"project":{{"name":"Notes","schemes":["Notes","NotesTests"]}}}}' ;;
  settings) echo '[{{"target":"Notes","buildSettings":{{"WRAPPER_EXTENSION":"app","TARGET_BUILD_DIR":"{folder}","FULL_PRODUCT_NAME":"'$(cat product)'.app"}}}}]' ;;
  build) echo "** BUILD SUCCEEDED **" ;;
esac
"#,
            folder = folder.display(),
        );
        std::fs::write(&xcodebuild, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&xcodebuild, std::fs::Permissions::from_mode(0o755)).unwrap();
        let again = Self {
            builder: XcodeBuilder {
                xcodebuild,
                derived_data_root: folder.join("Derived"),
            },
            request: BuildRequest {
                project: project.clone(),
                scheme: Some("Notes".into()),
                configuration: "Debug".into(),
            },
            device: sample_devices("fake").remove(0),
            folder,
        };
        std::fs::create_dir_all(again.derived().join("Build/Products")).unwrap();
        std::fs::write(again.derived().join("tether-build.log"), "the last build\n").unwrap();
        again
    }

    fn derived(&self) -> PathBuf {
        self.folder
            .join("Derived")
            .join(tether_core::build::derived_data_folder(
                &self.request.project.join("Notes.xcodeproj"),
            ))
    }

    fn on(&self, call: &str, shell: &str) {
        std::fs::write(self.folder.join(format!("on-{call}")), shell).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.folder.join("calls"))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn build(
        &self,
    ) -> (
        Result<tether_core::build::BuiltProduct, tether_core::build::BuildFailure>,
        Vec<BuildEvent>,
    ) {
        let events = Mutex::new(Vec::new());
        let result = self
            .builder
            .build(&self.request, &self.device, &|event: BuildEvent| {
                events.lock().unwrap().push(event)
            })
            .await;
        (result, events.into_inner().unwrap())
    }

    /// Waits until the process that wrote `<name>.pid` is gone.
    async fn gone(&self, name: &str) {
        let pid: i32 = std::fs::read_to_string(self.folder.join(format!("{name}.pid")))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only asks whether the process exists.
        eventually(|| unsafe { libc::kill(pid, 0) } != 0).await;
    }
}

fn whole_run() -> Vec<BuildEvent> {
    vec![
        BuildEvent::Step(BuildStep::OpeningProject),
        BuildEvent::Step(BuildStep::Building),
        BuildEvent::Log("** BUILD SUCCEEDED **".into()),
    ]
}

/// Each call waits for the others to have started, so running them one after another fails here.
#[tokio::test]
async fn a_repeated_build_does_everything_at_once() {
    let again = Repeated::new();
    again.on("list", "wait_for build.pid || exit 1");
    again.on("build", "wait_for settings.pid || exit 1");
    let (result, events) = again.build().await;
    assert_eq!(result.unwrap().bundle_id, "com.example.Old");
    assert_eq!(events, whole_run());
    let mut calls = again.calls();
    calls.sort();
    assert_eq!(calls, ["build", "list", "settings"]);
    assert_eq!(
        std::fs::read_to_string(again.derived().join("tether-build.log")).unwrap(),
        "** BUILD SUCCEEDED **\n"
    );
}

/// Without a scheme the list has to come first, but the settings still need not wait.
#[tokio::test]
async fn without_a_scheme_the_settings_are_read_beside_the_build() {
    let mut again = Repeated::new();
    again.request.scheme = None;
    again.on("build", "wait_for settings.pid || exit 1");
    let (result, events) = again.build().await;
    assert_eq!(result.unwrap().scheme, "Notes");
    assert_eq!(events, whole_run());
    assert_eq!(again.calls()[0], "list");
    assert_eq!(again.calls().len(), 3);
}

/// Two calls that both check out a changed package into one folder make the build fail.
#[tokio::test]
async fn the_settings_of_a_project_with_packages_are_read_after_the_build() {
    let again = Repeated::new();
    std::fs::write(
        again.request.project.join(PROJECT),
        "isa = XCRemoteSwiftPackageReference;",
    )
    .unwrap();
    again.on("list", "wait_for build.pid || exit 1");
    again.on("build", "sleep 0.3; touch built");
    again.on("settings", "[ -f built ] || exit 1");
    let (result, events) = again.build().await;
    result.unwrap();
    assert_eq!(events, whole_run());
    assert_eq!(again.calls().len(), 3);
    assert_eq!(again.calls()[2], "settings");
}

#[tokio::test]
async fn a_first_build_runs_alone() {
    let again = Repeated::new();
    std::fs::remove_dir_all(again.derived()).unwrap();
    let (result, events) = again.build().await;
    result.unwrap();
    assert_eq!(events, whole_run());
    assert_eq!(again.calls(), ["list", "build", "settings"]);
}

/// A build whose scheme can run a script first, or whose scheme cannot be read, may name its
/// product only as it builds. The app named before that is an outdated one that still exists.
#[tokio::test]
async fn a_build_that_renames_its_product_never_leads_to_the_old_one() {
    for scheme in [
        Some("<Scheme><BuildAction><PreActions/></BuildAction></Scheme>"),
        None,
    ] {
        let again = Repeated::new();
        let file = again.request.project.join(SCHEME);
        match scheme {
            Some(text) => std::fs::write(file, text).unwrap(),
            None => std::fs::remove_file(file).unwrap(),
        }
        again.on("build", "sleep 0.3; echo New > product");
        let (result, _) = again.build().await;
        let product = result.unwrap();
        assert_eq!(product.app, again.folder.join("New.app"), "{scheme:?}");
        assert_eq!(product.bundle_id, "com.example.New");
    }
}

/// Settings that could not be read beside the build, or that lead to no app, are read again.
#[tokio::test]
async fn settings_are_read_again_when_the_first_answer_is_no_use() {
    for early in ["exit 1", "echo Gone > product"] {
        let again = Repeated::new();
        again.on(
            "settings",
            &format!("if [ ! -f built ]; then {early}; touch read; else echo New > product; fi"),
        );
        again.on("build", "wait_for settings.pid; sleep 0.3; touch built");
        let (result, _) = again.build().await;
        assert_eq!(result.unwrap().bundle_id, "com.example.New", "{early}");
        assert_eq!(again.calls().len(), 4);
    }
}

#[tokio::test]
async fn an_unknown_scheme_is_named_and_leaves_no_build_behind() {
    let mut again = Repeated::new();
    again.request.scheme = Some("Nope".into());
    again.on(
        "build",
        "echo building; sleep 30 & echo $! > sleep.pid; wait",
    );
    again.on("list", "wait_for sleep.pid");
    let (result, events) = again.build().await;
    let failure = result.unwrap_err();
    assert_eq!(
        failure.report(),
        "Build and run failed while opening the project. Notes has no scheme named \"Nope\". Its schemes are: Notes, NotesTests."
    );
    assert_eq!(events, [BuildEvent::Step(BuildStep::OpeningProject)]);
    assert_eq!(
        std::fs::read_to_string(again.derived().join("tether-build.log")).unwrap(),
        "the last build\n"
    );
    again.gone("build").await;
    again.gone("sleep").await;
}

/// The build under the name that was asked for must have ended before the right one starts.
#[tokio::test]
async fn a_scheme_in_another_case_is_built_once_under_its_own_name() {
    let mut again = Repeated::new();
    again.request.scheme = Some("notes".into());
    again.on(
        "build",
        r#"case " $* " in
  *" notes "*) echo $$ > first.pid; exec sleep 30 ;;
  *) ! kill -0 $(cat first.pid) 2>/dev/null || { echo "error: two builds at once"; exit 1; } ;;
esac"#,
    );
    again.on("list", "wait_for first.pid");
    let (result, events) = again.build().await;
    assert_eq!(result.unwrap().scheme, "Notes");
    assert_eq!(events, whole_run());
}

#[tokio::test]
async fn a_failed_build_does_not_wait_for_the_settings_or_leave_them_running() {
    let again = Repeated::new();
    again.on("settings", "sleep 30 & echo $! > sleep.pid; wait");
    again.on(
        "build",
        "wait_for sleep.pid; echo 'a.swift:1:1: error: broken'; exit 65",
    );
    let (result, _) = tokio::time::timeout(Duration::from_secs(20), again.build())
        .await
        .expect("the failure waited for the settings");
    let failure = result.unwrap_err();
    assert_eq!(failure.message, "The build of Notes failed with 1 error:");
    assert_eq!(failure.details, ["a.swift:1:1: error: broken"]);
    again.gone("settings").await;
    again.gone("sleep").await;
}

#[tokio::test]
async fn cancelling_a_repeated_build_kills_every_call() {
    // Before and after the list has answered.
    for list in ["sleep 30", ""] {
        let again = Repeated::new();
        again.on("list", list);
        again.on("settings", "sleep 30 & echo $! > settings-sleep.pid; wait");
        again.on("build", "sleep 30 & echo $! > build-sleep.pid; wait");
        let started = || {
            ["list", "settings-sleep", "build-sleep"]
                .iter()
                .all(|name| {
                    std::fs::read_to_string(again.folder.join(format!("{name}.pid")))
                        .is_ok_and(|pid| pid.ends_with('\n'))
                })
        };
        tokio::select! {
            (result, _) = again.build() => panic!("{result:?}"),
            () = eventually(started) => {}
        }
        for name in ["list", "settings", "settings-sleep", "build", "build-sleep"] {
            again.gone(name).await;
        }
    }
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
