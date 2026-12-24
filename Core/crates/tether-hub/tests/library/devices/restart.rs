//! `restart_with_build` through a real hub: the hub names the build's app and sends the same
//! bytes again, the Mac compares them with what this hold installed, and a Mac that does not
//! offer the action is never asked.
use tether_hub_link::lease::server::Outcome;
use tether_hub_link::lease::{Code, DeviceOperation, Head};

use super::*;
use crate::lease::{ask, ask_for_channel, dial_channel, put};

/// What the test Mac saw when it restarted a device with a build.
#[derive(Default)]
pub(super) struct Rebuilds {
    apps: std::sync::Mutex<Vec<String>>,
    /// The launch arguments and variables that came with each.
    settings: std::sync::Mutex<Vec<Value>>,
    stall: AtomicBool,
    started: tokio::sync::Notify,
    cancelled: AtomicBool,
}

impl Rebuilds {
    pub(super) async fn run(
        &self,
        build: &agent::build::Staged,
        app: &str,
        settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> Reply {
        assert_eq!(build.path().file_name().unwrap(), "build-1.apk");
        assert_eq!(std::fs::read(build.path()).unwrap(), apk());
        self.apps.lock().unwrap().push(app.to_owned());
        (self.settings.lock().unwrap()).push(Value::Object(settings.clone()));
        if self.stall.load(Ordering::SeqCst) {
            // A circuit that ends drops this call, which counts as cancelled too.
            struct Ended<'a>(&'a AtomicBool);
            impl Drop for Ended<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _ended = Ended(&self.cancelled);
            self.started.notify_one();
            cancel.cancelled().await;
            return Reply::Failed {
                message: "Cancelled. Nothing was restarted.".into(),
            };
        }
        Reply::Done {
            text: "Restarted with the build: installed again, app data cleared, launched.".into(),
        }
    }
}

/// A device that installs whatever the hold's files hold.
pub(super) struct InstallsAtOnce;

#[async_trait]
impl LeaseDevice for InstallsAtOnce {
    async fn run(&self, operation: DeviceOperation, _: CancellationToken) -> Outcome {
        assert!(matches!(operation, DeviceOperation::Install { .. }));
        Code::Ok.into()
    }
}

struct Held {
    stream: WsByteStream<tether_hub_link::dial::HubStream>,
}

impl Held {
    async fn call(&mut self, tool: &str, arguments: Value) -> Reply {
        let what = format!("{tool} {arguments}");
        self.send(tool, arguments).await;
        agent::receive::<Reply>(&mut self.stream, MAX_REPLY)
            .await
            .unwrap_or_else(|error| panic!("{what} got no answer: {error}"))
    }

    async fn send(&mut self, tool: &str, arguments: Value) {
        agent::send(
            &mut self.stream,
            &Request {
                tool: tool.into(),
                arguments: arguments.as_object().unwrap().clone(),
            },
            MAX_REQUEST,
        )
        .await
        .unwrap();
    }
}

/// Everything a test keeps alive: the hub, the device token, the emulator's row, and the Mac.
type Setup = (Fleet, String, Value, (PageServer, Box<dyn std::any::Any>));

/// Starts a hub with one Mac and two library builds.
async fn fixture(name: &str, actions: Arc<TestMac>) -> Setup {
    let fleet = Fleet::start(name).await;
    let admin = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap().to_owned();
    let page = PageServer::start("studio").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Studio"), &page, actions, true)
        .await;
    for id in 1..=2 {
        assert_eq!(add(&fleet, &admin).await["id"], id);
    }
    let auth = format!("Bearer {key}");
    let emulator = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == "emulator")
            .cloned()
    };
    eventually("the emulator is listed", async || {
        emulator().await.is_some()
    })
    .await;
    let row = emulator().await.unwrap();
    (fleet, key, row, (page, Box::new(mac)))
}

async fn hold(fleet: &Fleet, key: &str, row: &Value) -> Held {
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let session = row["sessionId"].as_str().unwrap();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{session}"), key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    Held { stream }
}

fn refused(reply: Reply, expected: &str) {
    match reply {
        Reply::Failed { message } => assert_eq!(message, expected),
        _ => panic!("expected the refusal {expected:?}"),
    }
}

#[tokio::test]
async fn a_mac_without_the_action_is_never_asked_to_restart_with_a_build() {
    let actions = Arc::new(TestMac::default());
    let (fleet, key, row, _mac) = fixture("restart-unsupported", actions.clone()).await;
    assert!(row.get("restartWithBuild").is_none());
    let mut held = hold(&fleet, &key, &row).await;
    assert!(matches!(
        held.call("install_app", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    refused(
        held.call("restart_with_build", json!({"buildId":1})).await,
        agent::RESTART_UNSUPPORTED,
    );
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_hub_names_the_builds_app_and_resends_the_bytes_the_hold_installed() {
    let rebuilds = Arc::new(Rebuilds::default());
    let actions = Arc::new(TestMac {
        rebuilds: Some(rebuilds.clone()),
        ..Default::default()
    });
    let (fleet, key, row, _mac) = fixture("restart-with-build", actions.clone()).await;
    assert_eq!(row["restartWithBuild"], true);
    let mut held = hold(&fleet, &key, &row).await;

    // The client names a build only; anything else is refused before the Mac sees it.
    let only_id = "Use only a positive buildId from list_builds.";
    for arguments in [
        json!({}),
        json!({"buildId":0}),
        json!({"buildId":1,"bundle_id":"com.example.other"}),
        json!({"buildId":1,"launch":true}),
    ] {
        refused(held.call("restart_with_build", arguments).await, only_id);
    }
    assert!(matches!(
        held.call("restart_with_build", json!({"buildId":9})).await,
        Reply::Failed { .. }
    ));
    // Nothing installed on this hold yet: the Mac refuses before a byte is sent.
    refused(
        held.call("restart_with_build", json!({"buildId":1})).await,
        agent::RESTART_NOT_INSTALLED,
    );
    assert!(rebuilds.apps.lock().unwrap().is_empty());

    assert!(matches!(
        held.call("install_app", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    // Another build than the one installed is refused by the Mac.
    refused(
        held.call("restart_with_build", json!({"buildId":2})).await,
        agent::RESTART_NOT_INSTALLED,
    );
    assert!(matches!(
        held.call("restart_with_build", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    assert_eq!(*rebuilds.apps.lock().unwrap(), ["com.example.notes"]);
    // The restart did not install through the ordinary install path.
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 1);
    // The hold keeps the build: a second restart works without a new install.
    assert!(matches!(
        held.call("restart_with_build", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    assert_eq!(rebuilds.apps.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_client_that_leaves_during_the_restart_cancels_it_and_frees_the_device() {
    let rebuilds = Arc::new(Rebuilds::default());
    let actions = Arc::new(TestMac {
        rebuilds: Some(rebuilds.clone()),
        ..Default::default()
    });
    let (fleet, key, row, _mac) = fixture("restart-interrupted", actions.clone()).await;
    let mut held = hold(&fleet, &key, &row).await;
    assert!(matches!(
        held.call("install_app", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    rebuilds.stall.store(true, Ordering::SeqCst);
    let started = rebuilds.started.notified();
    held.send("restart_with_build", json!({"buildId":1})).await;
    timeout(Duration::from_secs(30), started).await.unwrap();
    drop(held);
    eventually("the restart was cancelled", async || {
        rebuilds.cancelled.load(Ordering::SeqCst)
    })
    .await;
    eventually("the hold was released", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;

    // The next holder starts without the earlier hold's installation.
    rebuilds.stall.store(false, Ordering::SeqCst);
    let mut next = hold(&fleet, &key, &row).await;
    refused(
        next.call("restart_with_build", json!({"buildId":1})).await,
        agent::RESTART_NOT_INSTALLED,
    );
    assert_eq!(rebuilds.apps.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_app_installed_through_the_holds_files_ends_the_restart_with_the_build() {
    let rebuilds = Arc::new(Rebuilds::default());
    let folder = tempfile::tempdir().unwrap();
    let actions = Arc::new(TestMac {
        rebuilds: Some(rebuilds.clone()),
        lease_folder: Some(folder.path().join("Lease Files")),
        ..Default::default()
    });
    let (fleet, key, row, _mac) = fixture("restart-after-files", actions.clone()).await;
    let mut held = hold(&fleet, &key, &row).await;
    let build = || json!({"buildId":1});
    assert!(matches!(
        held.call("install_app", build()).await,
        Reply::Done { .. }
    ));
    // Files alone do not touch the device: the restart still works.
    let grant = ask_for_channel(&mut held.stream).await.unwrap();
    let dialer = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let channel = dial_channel(&dialer, &key, &grant.key).await.unwrap();
    assert_eq!(put(&channel, "notes.apk", &apk()).await, Code::Ok);
    assert!(matches!(
        held.call("restart_with_build", build()).await,
        Reply::Done { .. }
    ));

    // An app installed from them may have replaced the build.
    let head = Head::Install {
        name: "notes.apk".into(),
    };
    let (_, answer) = ask(&channel, head).await.unwrap();
    assert_eq!(answer.code, Code::Ok);
    refused(
        held.call("restart_with_build", build()).await,
        agent::RESTART_NOT_INSTALLED,
    );
    assert_eq!(rebuilds.apps.lock().unwrap().len(), 1);

    // The build has to be installed again first.
    assert!(matches!(
        held.call("install_app", build()).await,
        Reply::Done { .. }
    ));
    assert!(matches!(
        held.call("restart_with_build", build()).await,
        Reply::Done { .. }
    ));
    assert_eq!(rebuilds.apps.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_restart_takes_the_hubs_launch_defaults_and_shows_no_value() {
    use std::os::unix::fs::PermissionsExt;

    let rebuilds = Arc::new(Rebuilds::default());
    let actions = Arc::new(TestMac {
        rebuilds: Some(rebuilds.clone()),
        ..Default::default()
    });
    let (fleet, key, row, _mac) = fixture("restart-defaults", actions.clone()).await;
    assert_eq!(row["restartSettings"], true);
    let partial = fleet.state_dir.join("launch-defaults.json.new");
    let defaults = json!({"com.example.notes": {
        "arguments": {"mode": "made-up-mode"},
        "environment": {"APP_SERVER": "https://staging.example.com/made-up"},
    }});
    std::fs::write(&partial, defaults.to_string()).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, fleet.state_dir.join("launch-defaults.json")).unwrap();
    let auth = format!("Bearer {key}");
    eventually("the hub follows the file", async || {
        let names = ok(fleet
            .send(
                "GET",
                "/api/v1/launch-defaults",
                &[("authorization", &auth)],
                "",
            )
            .await);
        names["items"][0]["app"] == "com.example.notes"
    })
    .await;
    let mut held = hold(&fleet, &key, &row).await;
    assert!(matches!(
        held.call("install_app", json!({"buildId":1})).await,
        Reply::Done { .. }
    ));
    // A caller cannot send settings of its own with a restart.
    refused(
        held.call(
            "restart_with_build",
            json!({"buildId":1,"arguments":{"mode":"mine"}}),
        )
        .await,
        "Use only a positive buildId from list_builds.",
    );
    let Reply::Done { text } = held.call("restart_with_build", json!({"buildId":1})).await else {
        panic!("the restart was refused");
    };
    // An emulator takes the arguments, and no variables.
    assert_eq!(
        *rebuilds.settings.lock().unwrap(),
        [json!({"arguments": {"mode": "made-up-mode"}})]
    );
    assert!(text.starts_with(agent::restart::DONE), "{text}");
    assert!(text.contains("started without APP_SERVER"), "{text}");
    assert!(!text.contains("made-up-mode"), "{text}");

    // The hub's own refusal is passed on as it is: the Mac was not asked.
    for file in std::fs::read_dir(fleet.state_dir.join("library")).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let mut data = std::fs::read(&path).unwrap();
            data.push(0);
            std::fs::write(path, data).unwrap();
        }
    }
    refused(
        held.call("restart_with_build", json!({"buildId":1})).await,
        "The build file has changed.",
    );
    assert_eq!(rebuilds.apps.lock().unwrap().len(), 1);
}
