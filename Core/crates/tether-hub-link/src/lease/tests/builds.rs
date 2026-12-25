//! Builds the hub sends to a held device, beside the hold's channel: marked while the device works
//! with them, waited for when the hold is cut off, and one at a time with the channel's operations.

use std::sync::atomic::AtomicUsize;

use serde_json::{Map, Value};
use tokio::io::DuplexStream;
use tokio::sync::Semaphore;

use super::super::markers::may_still_run;
use super::super::server::End;
use super::*;
use crate::agent::{
    MAX_REPLY, MAX_REQUEST, RESTART_WITH_BUILD, Rebuilt, SAVE_BASELINE, SAVE_REFUSED, receive,
    send, serve,
};
use crate::lab::LAB_UNFINISHED;

const LAB_PHONE: &str = "lab-ios-0123abcd";

/// An agent that works with each build until it is let go, and says how that ended.
struct Builder {
    works: AtomicUsize,
    go: Semaphore,
    end: Mutex<End>,
    cancelled: AtomicBool,
    device: Option<Arc<dyn LeaseDevice>>,
    /// The build an app's data is cleared with.
    kept: Mutex<Option<build::Staged>>,
}

impl Builder {
    fn new(device: Option<Arc<dyn LeaseDevice>>) -> Arc<Self> {
        Arc::new(Self {
            works: AtomicUsize::new(0),
            go: Semaphore::new(0),
            end: Mutex::new(End::Known),
            cancelled: AtomicBool::new(false),
            device,
            kept: Mutex::default(),
        })
    }

    async fn work(&self, build: &build::Staged, cancel: CancellationToken) -> Reply {
        self.works.fetch_add(1, Ordering::SeqCst);
        self.go.acquire().await.unwrap().forget();
        // The build stays as long as the device works with it.
        assert!(build.path().exists());
        self.cancelled
            .store(cancel.is_cancelled(), Ordering::SeqCst);
        build.ended(*self.end.lock().unwrap());
        Reply::Done {
            text: "Done.".into(),
        }
    }

    async fn working(&self, times: usize) {
        assert!(
            until(Duration::from_secs(5), || self.works.load(Ordering::SeqCst)
                == times)
            .await,
            "the device works with build {times}"
        );
    }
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
    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply {
        match self.kept_build(&request) {
            Some(build) => self.work(&build, cancel).await,
            None => Reply::Done {
                text: "Done.".into(),
            },
        }
    }
    fn kept_build(&self, request: &Request) -> Option<build::Staged> {
        let kept = self.kept.lock().unwrap().clone();
        kept.filter(|_| request.tool == "clear_app_data")
    }
    async fn install(&self, build: &build::Staged, cancel: CancellationToken) -> Reply {
        self.work(build, cancel).await
    }
    async fn restart_with_build(
        &self,
        build: &build::Staged,
        _app: &str,
        _settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> Rebuilt {
        Rebuilt {
            reply: self.work(build, cancel).await,
            changed: true,
        }
    }
    async fn release(&self) {}
    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        self.device.clone()
    }
}

/// The hub's end of a circuit that holds "device" with `builder`.
async fn hold(registry: &Arc<Registry>, builder: &Arc<Builder>) -> DuplexStream {
    hold_on(registry, builder, "device").await
}

async fn hold_on(registry: &Arc<Registry>, builder: &Arc<Builder>, device: &str) -> DuplexStream {
    let agent = registry
        .wrap("circuit".into(), device.into(), builder.clone())
        .unwrap();
    let (mut hub, mac) = tokio::io::duplex(1 << 20);
    tokio::spawn(serve(mac, agent, true));
    assert!(matches!(answer(&mut hub).await, Reply::Ready));
    hub
}

async fn answer(hub: &mut DuplexStream) -> Reply {
    tokio::time::timeout(Duration::from_secs(5), receive(hub, MAX_REPLY))
        .await
        .expect("the Mac answers")
        .unwrap()
}

/// Ask for `tool` with build 7 and send its bytes, as the hub does.
async fn send_build(hub: &mut DuplexStream, tool: &str) {
    let mut arguments = serde_json::json!({"buildId": 7});
    if tool == RESTART_WITH_BUILD {
        arguments["bundle_id"] = "com.example.lakeside".into();
    }
    let request = serde_json::json!({"tool": tool, "arguments": arguments});
    send(hub, &request, MAX_REQUEST).await.unwrap();
    assert!(matches!(answer(hub).await, Reply::ReceiveBuild));
    let bytes = b"lakeside build";
    let head = build::Build {
        id: 7,
        platform: build::Platform::Ios,
        bytes: bytes.len() as u64,
        target: Default::default(),
    };
    send(hub, &head, 1024).await.unwrap();
    let digest = build::transfer(&mut bytes.as_slice(), hub, bytes.len() as u64)
        .await
        .unwrap();
    hub.write_all(&digest).await.unwrap();
}

/// How many operations the disk says are under way.
fn running_markers(registry: &Registry) -> usize {
    std::fs::read_dir(registry.session_folder())
        .unwrap()
        .filter(|entry| {
            let path = entry.as_ref().unwrap().path();
            path.extension().is_some_and(|kind| kind == "running")
        })
        .count()
}

#[tokio::test]
async fn a_build_is_marked_while_the_device_works_with_it() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    let mut hub = hold(&registry, &builder).await;
    for (works, tool) in [(1, "install_app"), (2, RESTART_WITH_BUILD)] {
        assert_eq!(running_markers(&registry), 0);
        send_build(&mut hub, tool).await;
        builder.working(works).await;
        // A Tether that crashed now would keep the device out when it starts again.
        assert_eq!(running_markers(&registry), 1, "{tool}");
        builder.go.add_permits(1);
        assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
        assert_eq!(running_markers(&registry), 0, "{tool}");
    }
    assert!(!builder.cancelled.load(Ordering::SeqCst));
    drop(hub);
    registry.wait_for_releases(Duration::from_secs(5)).await;
    assert_eq!(unavailable_reason(&registry, "device"), None);
}

#[tokio::test]
async fn a_hold_cut_off_during_a_build_keeps_the_device_from_the_next() {
    for (tool, reason) in [
        ("install_app", QUARANTINED_UNSURE),
        (RESTART_WITH_BUILD, QUARANTINED_RESTART),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let registry = hasty_registry(folder.path());
        let builder = Builder::new(None);
        let mut hub = hold(&registry, &builder).await;
        let mut works = 1;
        if tool == RESTART_WITH_BUILD {
            builder.go.add_permits(1);
            send_build(&mut hub, "install_app").await;
            assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
            works = 2;
        }
        *builder.end.lock().unwrap() = End::Stopped;
        send_build(&mut hub, tool).await;
        builder.working(works).await;
        drop(hub);
        // The work goes on past the time the release waits for it.
        assert!(
            until(CLEANUP_LIMIT + Duration::from_secs(3), || {
                registry.is_quarantined("device")
            })
            .await,
            "{tool}"
        );
        assert_eq!(
            unavailable_reason(&registry, "device").as_deref(),
            Some(QUARANTINED_RUNNING)
        );
        builder.go.add_permits(1);
        assert!(
            until(Duration::from_secs(5), || {
                unavailable_reason(&registry, "device").as_deref() == Some(reason)
            })
            .await,
            "{tool}: cut off, so it may go on in the system"
        );
        assert!(builder.cancelled.load(Ordering::SeqCst));
        assert_eq!(builder.works.load(Ordering::SeqCst), works, "never again");
        // An install ends with a shutdown. A restart may be on its way through its own, after
        // which the device still starts.
        assert_eq!(
            reason_in_state(&registry, "device", "shutdown").as_deref(),
            (tool == RESTART_WITH_BUILD).then_some(reason)
        );
    }
}

#[tokio::test]
async fn a_build_that_met_its_limit_keeps_the_device_until_a_shutdown() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    *builder.end.lock().unwrap() = End::TimedOut;
    builder.go.add_permits(1);
    let mut hub = hold(&registry, &builder).await;
    send_build(&mut hub, "install_app").await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    // The hold itself goes on.
    assert!(!registry.is_quarantined("device"));
    drop(hub);
    registry.wait_for_releases(Duration::from_secs(5)).await;
    assert_eq!(
        unavailable_reason(&registry, "device").as_deref(),
        Some(QUARANTINED_TIMED_OUT)
    );
    assert_eq!(reason_in_state(&registry, "device", "shutdown"), None);
}

#[tokio::test]
async fn a_restart_that_met_its_limit_ends_with_a_shutdown_after_the_device_ran_again() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    builder.go.add_permits(2);
    let mut hub = hold(&registry, &builder).await;
    send_build(&mut hub, "install_app").await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    *builder.end.lock().unwrap() = End::TimedOut;
    send_build(&mut hub, RESTART_WITH_BUILD).await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    drop(hub);
    registry.wait_for_releases(Duration::from_secs(5)).await;
    let late = Some(QUARANTINED_RESTART_TIMED_OUT.to_owned());
    // The restart's own way: off, starting, running.
    for state in ["shuttingDown", "shutdown", "shutdown", "booting", "booted"] {
        assert_eq!(reason_in_state(&registry, "device", state), late, "{state}");
    }
    // Somebody shut the device down after it.
    assert_eq!(reason_in_state(&registry, "device", "shutdown"), None);
    assert!(!registry.is_quarantined("device"));
    assert_eq!(running_markers(&registry), 0);
}

#[tokio::test]
async fn an_ended_restart_does_not_change_how_a_later_install_is_judged() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    builder.go.add_permits(3);
    let mut hub = hold(&registry, &builder).await;
    for tool in ["install_app", RESTART_WITH_BUILD] {
        send_build(&mut hub, tool).await;
        assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    }
    *builder.end.lock().unwrap() = End::TimedOut;
    send_build(&mut hub, "install_app").await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    drop(hub);
    registry.wait_for_releases(Duration::from_secs(5)).await;
    assert_eq!(
        unavailable_reason(&registry, "device").as_deref(),
        Some(QUARANTINED_TIMED_OUT)
    );
    assert_eq!(reason_in_state(&registry, "device", "shutdown"), None);
}

#[tokio::test]
async fn a_build_waits_its_turn_behind_an_operation_of_the_channel() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let gate = Arc::new(Gate::default());
    let builder = Builder::new(Some(gate.clone()));
    builder.go.add_permits(2);
    let mut hub = hold(&registry, &builder).await;
    send_build(&mut hub, "install_app").await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));

    let (opener, _drive) = deliver(&registry, "circuit").await;
    let stored = put(&opener, "a.txt", EntryKind::File, b"x", false).await;
    assert_eq!(stored.code, Code::Ok);
    let mut push = opener.open().await.unwrap();
    let head = Head::PushApp {
        name: "a.txt".into(),
        app: "com.example.lakeside".into(),
        path: "Documents/a.txt".into(),
    };
    data::send_head(&mut push, &head).await.unwrap();
    assert!(
        until(Duration::from_secs(5), || gate.calls.load(Ordering::SeqCst)
            == 1)
        .await
    );
    send_build(&mut hub, RESTART_WITH_BUILD).await;
    let Reply::Failed { message } = answer(&mut hub).await else {
        panic!("expected a refusal");
    };
    assert_eq!(
        message,
        format!("{} Nothing was restarted.", server::DEVICE_BUSY)
    );
    assert_eq!(builder.works.load(Ordering::SeqCst), 1);

    // Once the channel's operation ended, the hold's installation still counts.
    gate.open.notify_one();
    let pushed: Answer = data::receive_head(&mut push, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(pushed.code, Code::Ok);
    send_build(&mut hub, RESTART_WITH_BUILD).await;
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    assert_eq!(builder.works.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_save_waits_for_no_operation_and_lets_none_start_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let gate = Arc::new(Gate::default());
    let builder = Builder::new(Some(gate.clone()));
    let agent = registry
        .wrap("circuit".into(), "device".into(), builder.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let save = || {
        let arguments = serde_json::json!({"name": "shop@1", "save": "5f2a"});
        let request = Request {
            tool: SAVE_BASELINE.into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        agent.call(request, CancellationToken::new())
    };
    let (opener, _drive) = deliver(&registry, "circuit").await;
    let stored = put(&opener, "a.txt", EntryKind::File, b"x", false).await;
    assert_eq!(stored.code, Code::Ok);
    let head = Head::PushApp {
        name: "a.txt".into(),
        app: "com.example.lakeside".into(),
        path: "Documents/a.txt".into(),
    };
    let mut push = opener.open().await.unwrap();
    data::send_head(&mut push, &head).await.unwrap();
    assert!(
        until(Duration::from_secs(5), || gate.calls.load(Ordering::SeqCst)
            == 1)
        .await
    );
    // A file is on its way into the device.
    let Reply::Failed { message } = save().await else {
        panic!("expected a refusal");
    };
    assert!(
        message.starts_with(SAVE_REFUSED) && message.contains(server::DEVICE_BUSY),
        "{message}"
    );
    gate.open.notify_one();
    let pushed: Answer = data::receive_head(&mut push, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(pushed.code, Code::Ok);

    assert!(matches!(save().await, Reply::Done { .. }));
    let mut push = opener.open().await.unwrap();
    data::send_head(&mut push, &head).await.unwrap();
    let late: Answer = data::receive_head(&mut push, Duration::from_secs(5))
        .await
        .unwrap();
    assert_ne!(late.code, Code::Ok);
    assert_eq!(gate.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_lab_phone_stays_closed_while_an_install_of_its_last_hold_may_go_on() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    *builder.end.lock().unwrap() = End::Stopped;
    let mut hub = hold_on(&registry, &builder, LAB_PHONE).await;
    assert!(
        registry.take_slot("circuit").is_none(),
        "it takes no channel"
    );
    assert!(!may_still_run(folder.path(), LAB_PHONE, 0));
    send_build(&mut hub, "install_app").await;
    builder.working(1).await;
    assert_eq!(running_markers(&registry), 1);
    assert!(may_still_run(folder.path(), LAB_PHONE, 0));
    assert!(!may_still_run(folder.path(), "lab-ios-0123abce", 0));
    drop(hub);
    // The install goes on past the time the release waits for it, then is cut off.
    assert!(
        until(CLEANUP_LIMIT + Duration::from_secs(3), || {
            registry.is_quarantined(LAB_PHONE)
        })
        .await
    );
    builder.go.add_permits(1);
    assert!(
        until(Duration::from_secs(5), || {
            builder.cancelled.load(Ordering::SeqCst)
        })
        .await
    );
    registry.wait_for_releases(Duration::from_secs(5)).await;
    assert!(may_still_run(folder.path(), LAB_PHONE, 0));
    // Nothing tells the operator to shut the phone down.
    assert_eq!(
        unavailable_reason(&registry, LAB_PHONE).as_deref(),
        Some(LAB_UNFINISHED)
    );
}

#[tokio::test]
async fn clearing_an_app_with_its_build_is_marked_like_an_install() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let builder = Builder::new(None);
    let mut hub = hold_on(&registry, &builder, LAB_PHONE).await;
    let clear = serde_json::json!({
        "tool": "clear_app_data", "arguments": {"bundle_id": "com.example.lakeside"},
    });
    // Without a build it is a call like any other.
    send(&mut hub, &clear, MAX_REQUEST).await.unwrap();
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    assert_eq!(builder.works.load(Ordering::SeqCst), 0);

    let build = build::Staged::for_tests("a.ipa", b"build", build::Target::Device);
    *builder.kept.lock().unwrap() = Some(build);
    *builder.end.lock().unwrap() = End::TimedOut;
    send(&mut hub, &clear, MAX_REQUEST).await.unwrap();
    builder.working(1).await;
    assert_eq!(running_markers(&registry), 1);
    builder.go.add_permits(1);
    assert!(matches!(answer(&mut hub).await, Reply::Done { .. }));
    drop(hub);
    registry.wait_for_releases(Duration::from_secs(5)).await;
    assert!(may_still_run(folder.path(), LAB_PHONE, 0));
    // The phone's operator made sure of it later.
    assert!(!may_still_run(folder.path(), LAB_PHONE, i64::MAX));
    assert_eq!(running_markers(&registry), 0);
    assert_eq!(unavailable_reason(&registry, LAB_PHONE), None);
}
