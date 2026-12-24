//! `restart_with_build` on the Mac's side of a device circuit: only the build this circuit
//! installed, only the same bytes, and nothing repeated after a failure.
use super::*;

#[derive(Default)]
struct Builder {
    installs: AtomicUsize,
    restarts: AtomicUsize,
    fail_restart: AtomicBool,
    /// Refuse before the restart, as a declined question or a refused start turn does.
    decline: AtomicBool,
    apps: std::sync::Mutex<Vec<String>>,
    settings: std::sync::Mutex<Vec<Value>>,
}

#[async_trait::async_trait]
impl DeviceAgent for Builder {
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn call(&self, _: Request, _: CancellationToken) -> Reply {
        Reply::Failed {
            message: "Unsupported device operation or arguments.".into(),
        }
    }

    async fn install(&self, _: &build::Staged, _: CancellationToken) -> Reply {
        self.installs.fetch_add(1, Ordering::SeqCst);
        Reply::Done {
            text: "Build installed.".into(),
        }
    }

    async fn restart_with_build(
        &self,
        build: &build::Staged,
        app: &str,
        settings: &Map<String, Value>,
        _: CancellationToken,
    ) -> Rebuilt {
        assert!(build.path().exists());
        if self.decline.load(Ordering::SeqCst) {
            return Rebuilt {
                reply: Reply::Failed {
                    message: "The Mac declined the restart with the build, or the hold ended. Nothing was restarted.".into(),
                },
                changed: false,
            };
        }
        self.restarts.fetch_add(1, Ordering::SeqCst);
        self.apps.lock().unwrap().push(app.to_owned());
        (self.settings.lock().unwrap()).push(Value::Object(settings.clone()));
        if self.fail_restart.load(Ordering::SeqCst) {
            return Rebuilt {
                reply: Reply::Failed {
                    message: "The install step failed after the restart.".into(),
                },
                changed: true,
            };
        }
        Rebuilt {
            reply: Reply::Done {
                text: "Restarted with the build.".into(),
            },
            changed: true,
        }
    }

    async fn installed(&self, app: &str, _: CancellationToken) -> bool {
        app == "com.example.lakeside"
    }

    async fn release(&self) {}
}

async fn open(library_transfers: bool) -> (DuplexStream, Arc<Builder>) {
    let mac = Arc::new(Builder::default());
    let (mut hub, host) = duplex(256 * 1024);
    tokio::spawn(serve(host, mac.clone(), library_transfers));
    assert!(matches!(reply(&mut hub).await, Reply::Ready));
    (hub, mac)
}

async fn ask(hub: &mut DuplexStream, tool: &str, arguments: Value) {
    send(
        hub,
        &json!({"tool":tool,"arguments":arguments}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
}

/// The hub's side of a build transfer, as `transfer_build` does it.
async fn send_build(hub: &mut DuplexStream, id: i64, contents: &[u8]) {
    assert!(matches!(reply(hub).await, Reply::ReceiveBuild));
    send(
        hub,
        &build::Build {
            id,
            platform: build::Platform::Ios,
            bytes: contents.len() as u64,
            target: Default::default(),
        },
        1024,
    )
    .await
    .unwrap();
    let mut source = contents;
    let digest = build::transfer(&mut source, hub, contents.len() as u64)
        .await
        .unwrap();
    hub.write_all(&digest).await.unwrap();
}

async fn install(hub: &mut DuplexStream, id: i64, contents: &[u8]) {
    ask(hub, "install_app", json!({"buildId":id})).await;
    send_build(hub, id, contents).await;
    assert!(matches!(reply(hub).await, Reply::Done { .. }));
}

fn restart(id: i64) -> Value {
    json!({"buildId":id,"bundle_id":"com.example.lakeside"})
}

fn refused_with(reply: Reply, expected: &str) {
    assert!(
        matches!(&reply, Reply::Failed { message } if message == expected),
        "unexpected reply"
    );
}

#[tokio::test]
async fn a_hold_that_installed_nothing_is_refused_before_any_build_is_sent() {
    let (mut hub, mac) = open(true).await;
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    // The circuit still works afterwards, and nothing reached the device.
    install(&mut hub, 7, b"lakeside build").await;
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_same_bytes_restart_the_device_once_with_the_builds_app() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 1);
    assert_eq!(*mac.apps.lock().unwrap(), ["com.example.lakeside"]);
    // The installation is still this hold's: a second restart is allowed.
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_launch_settings_of_a_restart_reach_the_agent_only_when_a_launch_would_take_them() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    let with = |key: &str, value: Value| {
        let mut arguments = restart(7);
        arguments[key] = value;
        arguments
    };
    for bad in [
        with("arguments", json!("mode")),
        with("environment", json!({"PATH": "/made/up"})),
        with("terminate_running", json!(true)),
    ] {
        ask(&mut hub, RESTART_WITH_BUILD, bad).await;
        refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    }
    let mut arguments = with("arguments", json!({"mode": "demo"}));
    arguments["environment"] = json!({"APP_SERVER": "made-up"});
    ask(&mut hub, RESTART_WITH_BUILD, arguments).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(
        *mac.settings.lock().unwrap(),
        [json!({"arguments": {"mode": "demo"}, "environment": {"APP_SERVER": "made-up"}})]
    );
}

#[tokio::test]
async fn another_build_or_other_bytes_are_refused_before_the_restart() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    ask(&mut hub, RESTART_WITH_BUILD, restart(8)).await;
    refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"another build").await;
    refused_with(reply(&mut hub).await, RESTART_OTHER_BYTES);
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_failed_step_is_reported_once_and_the_installation_is_no_longer_trusted() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    mac.fail_restart.store(true, Ordering::SeqCst);
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(
        matches!(reply(&mut hub).await, Reply::Failed { message } if message.contains("install step"))
    );
    // Nothing is repeated, and the next restart needs a new install first.
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refusal_before_the_restart_keeps_the_installation() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    mac.decline.store(true, Ordering::SeqCst);
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(
        matches!(reply(&mut hub).await, Reply::Failed { message } if message.contains("Nothing was restarted"))
    );
    // The installation the hold verified is still trusted, by a flow's check and by a restart.
    let receipt = format!(
        "7:{}",
        build::sha256_hex(
            ring::digest::digest(&ring::digest::SHA256, b"lakeside build")
                .as_ref()
                .try_into()
                .unwrap()
        )
    );
    ask(
        &mut hub,
        "check_flow",
        json!({"installation": receipt, "bundle_id": "com.example.lakeside"}),
    )
    .await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { text } if text == "build-ready"));
    mac.decline.store(false, Ordering::SeqCst);
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_replacing_install_or_a_shutdown_ends_the_trusted_installation() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    // An install that is refused before the transfer still makes the old one uncertain.
    ask(&mut hub, "install_app", json!({"buildId":0})).await;
    let _ = reply(&mut hub).await;
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn a_mac_that_keeps_too_many_builds_refuses_one_and_keeps_the_hold() {
    let (mut hub, mac) = open(true).await;
    install(&mut hub, 7, b"lakeside build").await;
    let room = build::copies();
    let taken = room.available_permits() as u32;
    let others = room.acquire_many(taken).await.unwrap();
    // Another install and a restart: neither asks for a byte, and neither touches the device.
    for (tool, arguments) in [
        ("install_app", json!({"buildId":8})),
        (RESTART_WITH_BUILD, restart(7)),
    ] {
        ask(&mut hub, tool, arguments).await;
        refused_with(reply(&mut hub).await, build::TOO_MANY_BUILDS);
    }
    assert_eq!(mac.installs.load(Ordering::SeqCst), 1);
    // With room again the hold goes on, and the build it installed before is still trusted.
    drop(others);
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_build_waits_for_the_copy_of_another_one() {
    let (mut hub, mac) = open(true).await;
    let room = build::copies();
    let others = room
        .acquire_many(room.available_permits() as u32)
        .await
        .unwrap();
    ask(&mut hub, "install_app", json!({"buildId":7})).await;
    tokio::task::yield_now().await;
    drop(others);
    send_build(&mut hub, 7, b"lakeside build").await;
    assert!(matches!(reply(&mut hub).await, Reply::Done { .. }));
    assert_eq!(mac.installs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_link_without_library_transfers_never_restarts_with_a_build() {
    let (mut hub, mac) = open(false).await;
    ask(&mut hub, RESTART_WITH_BUILD, restart(7)).await;
    refused_with(reply(&mut hub).await, RESTART_NOT_INSTALLED);
    assert_eq!(mac.restarts.load(Ordering::SeqCst), 0);
}

#[test]
fn only_a_build_id_and_the_hubs_app_id_reach_the_mac() {
    for (arguments, build, operation) in [
        (json!({"buildId":7}), true, false),
        (
            json!({"buildId":7,"bundle_id":"com.example.lakeside"}),
            true,
            true,
        ),
        (
            json!({"buildId":0,"bundle_id":"com.example.lakeside"}),
            false,
            false,
        ),
        (
            json!({"buildId":7,"bundle_id":"com.example.*"}),
            false,
            false,
        ),
        (json!({"buildId":7,"bundle_id":7}), false, false),
        (json!({"buildId":7,"device":"other"}), false, false),
        (
            json!({"buildId":7,"bundle_id":"com.example.lakeside","path":"/tmp/x.ipa"}),
            false,
            false,
        ),
        (json!({"bundle_id":"com.example.lakeside"}), false, false),
    ] {
        let request = Request {
            tool: RESTART_WITH_BUILD.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        assert_eq!(request.build_id().is_some(), build, "{arguments}");
        assert_eq!(request.operation().is_some(), operation, "{arguments}");
    }
    let request = Request {
        tool: RESTART_WITH_BUILD.into(),
        arguments: Map::new(),
    };
    assert_eq!(
        request.operation_limit(START_SECONDS),
        Duration::from_secs(630)
    );
    assert_eq!(
        request.host_reply_limit(START_SECONDS),
        Duration::from_secs(645)
    );
    // The Mac's limit holds a restart as long as a boot, then the bounded install, with room for
    // the clear and the launch; the hub waits for the reply a little longer than that.
    let boot = Request {
        tool: "boot_device".into(),
        arguments: Map::new(),
    };
    assert!(
        request.operation_limit(START_SECONDS)
            >= boot.operation_limit(START_SECONDS)
                // The install's bound on the Mac, then the clear and the launch.
                + Duration::from_secs(120)
                + Duration::from_secs(120)
    );
    assert!(request.host_reply_limit(START_SECONDS) > request.operation_limit(START_SECONDS));
    // Launch variables are a second question for the person at the Mac.
    let asked = Request {
        tool: RESTART_WITH_BUILD.into(),
        arguments: Map::from_iter([("environment".into(), serde_json::json!({"A": "1"}))]),
    };
    assert_eq!(
        asked.operation_limit(START_SECONDS),
        request.operation_limit(START_SECONDS) + Duration::from_secs(120)
    );
}
