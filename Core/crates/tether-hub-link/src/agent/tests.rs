use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio::io::{DuplexStream, duplex};
use tokio::sync::Notify;
use tokio::time::advance;

use super::*;

#[tokio::test(start_paused = true)]
async fn agent_deadline_never_polls_a_buffered_grant_or_reply_after_expiry() {
    use futures_util::FutureExt;

    for seconds in [15, 25, 375, 400] {
        let budget = Duration::from_secs(seconds);
        for offset in [-1_i64, 0, 1] {
            let (mut sender, mut receiver) = duplex(64);
            let mut work = std::pin::pin!(with_deadline(budget, receiver.read_u32()));
            assert!(work.as_mut().now_or_never().is_none());
            sender.write_u32(42).await.unwrap();
            advance(Duration::from_millis(
                (seconds * 1000).checked_add_signed(offset).unwrap(),
            ))
            .await;
            let result = work.await;
            if offset < 0 {
                assert_eq!(result.unwrap().unwrap(), 42);
            } else {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn agent_deadline_does_not_resume_an_unwritten_command_at_expiry() {
    use futures_util::FutureExt;

    let (mut sender, mut receiver) = duplex(1);
    sender.write_u8(1).await.unwrap();
    let budget = Duration::from_secs(5);
    {
        let mut write = std::pin::pin!(with_deadline(budget, sender.write_u8(2)));
        assert!(write.as_mut().now_or_never().is_none());
        assert_eq!(receiver.read_u8().await.unwrap(), 1);
        advance(budget).await;
        let result = write.await;
        assert!(receiver.read_u8().now_or_never().is_none());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
    assert!(
        with_deadline(budget, std::future::pending::<()>())
            .await
            .is_err()
    );
}

#[test]
fn keyboard_controls_accept_no_arguments_on_the_mac() {
    for tool in ["hide_keyboard", "toggle_keyboard"] {
        let mut request = Request {
            tool: tool.into(),
            arguments: Map::new(),
        };
        assert_eq!(request.operation(), Some((tool, Map::new())));
        for key in [
            "device",
            "sessionId",
            "key",
            "submit",
            "capture",
            "approval",
        ] {
            request.arguments = Map::from_iter([(key.into(), json!("unexpected"))]);
            assert!(request.operation().is_none());
        }
    }
}

#[test]
fn rotation_allows_only_a_bounded_integer_timeout_without_device_override() {
    for (options, valid) in [
        (json!({}), true),
        (json!({"timeout_ms":1}), true),
        (json!({"timeout_ms":600000}), true),
        (json!({"timeout_ms":0}), false),
        (json!({"timeout_ms":600001}), false),
        (json!({"timeout_ms":2.5}), false),
        (json!({"timeout_ms":"100"}), false),
        (json!({"timeout_ms":100,"device":"other"}), false),
    ] {
        let mut arguments = options.as_object().unwrap().clone();
        arguments.insert("orientation".into(), json!("portrait"));
        let request = Request {
            tool: "rotate".into(),
            arguments,
        };
        assert_eq!(request.operation().is_some(), valid, "{options}");
    }
}

#[test]
fn immediate_admission_is_stripped_only_from_a_plain_boot() {
    for (tool, args, valid, immediate) in [
        ("boot_device", json!({}), true, false),
        ("boot_device", json!({"admission":"immediate"}), true, true),
        (
            "boot_device",
            json!({"admission":"immediate","serviceTier":{"name":"slim","keep":["push"]}}),
            true,
            true,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","serviceTier":null}),
            false,
            false,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","serviceTier":{"name":"slim","keep":["arbitrary"]}}),
            false,
            false,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","serviceTier":{"name":"stock","keep":[]},"device":"other"}),
            false,
            false,
        ),
        (
            "boot_device",
            json!({"serviceTier":{"name":"lean","keep":[]}}),
            false,
            false,
        ),
        (
            "restart_device",
            json!({"admission":"immediate","serviceTier":{"name":"lean","keep":[]}}),
            false,
            false,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","limits":true}),
            true,
            true,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","limits":true,"serviceTier":{"name":"slim","keep":[]}}),
            true,
            true,
        ),
        (
            "boot_device",
            json!({"admission":"immediate","limits":false}),
            false,
            false,
        ),
        ("boot_device", json!({"limits":true}), false, false),
        (
            "boot_device",
            json!({"admission":"immediate","limits":true,"device":"other"}),
            false,
            false,
        ),
        ("boot_device", json!({"admission":true}), false, false),
        ("boot_device", json!({"admission":"force"}), false, false),
        (
            "boot_device",
            json!({"admission":"immediate","device":"other"}),
            false,
            false,
        ),
        (
            "shutdown_device",
            json!({"admission":"immediate"}),
            false,
            false,
        ),
    ] {
        let request = Request {
            tool: tool.into(),
            arguments: args.as_object().unwrap().clone(),
        };
        assert_eq!(request.immediate_start(), immediate, "{tool}: {args}");
        assert_eq!(
            request.operation(),
            valid.then(|| ("boot_device", Map::new()))
        );
    }
}

#[test]
fn unknown_or_ambiguous_waits_cannot_authorize_a_retry() {
    for invalid in [
        json!({"status":"waiting"}),
        json!({"status":"waiting","reason":"busy"}),
        json!({"status":"waiting","reason":"load","text":"Done."}),
        json!({"status":"failed","reason":"load","message":"load"}),
    ] {
        assert!(serde_json::from_value::<Reply>(invalid).is_err());
    }
    let error = json!({"status":"failed","message":Admission::Load.to_string()});
    assert!(matches!(
        serde_json::from_value::<Reply>(error).unwrap(),
        Reply::Failed { .. }
    ));
}

#[test]
fn fleet_launch_permits_named_arguments_but_no_environment_device_or_positional_flags() {
    for (overrides, allowed) in [
        (
            json!({"arguments":{"language":"en","count":4,"debug":true},"terminate_running":true}),
            true,
        ),
        (json!({"terminate_running":false}), true),
        (json!({"terminate_running":"true"}), false),
        (json!({"arguments":["--flag"]}), false),
        (json!({"arguments":"plain"}), false),
        (json!({"environment":{"NAME":"value"}}), false),
        (json!({"device":"other"}), false),
        (json!({"path":"other.app"}), false),
        (json!({"buildId":1}), false),
    ] {
        let mut arguments = overrides.as_object().unwrap().clone();
        arguments.insert("bundle_id".into(), json!("com.example.Notes"));
        let request = Request {
            tool: "launch_app".into(),
            arguments,
        };
        assert_eq!(request.operation().is_some(), allowed, "{overrides}");
        assert_eq!(request.build_id(), None);
    }
}

#[test]
fn field_replacement_is_an_explicit_boolean_and_does_not_authorize_submission() {
    for (arguments, allowed) in [
        (json!({"text":"","clear":true}), true),
        (json!({"text":"test","clear":false}), true),
        (json!({"clear":true}), false),
        (json!({"text":null,"clear":true}), false),
        (json!({"text":"test","clear":1}), false),
        (json!({"text":"test","submit":true}), false),
        (json!({"text":"test","device":"other"}), false),
    ] {
        let request = Request {
            tool: "type_text".into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        assert_eq!(request.operation().is_some(), allowed);
    }
}

#[test]
fn app_reset_accepts_only_a_single_exact_bundle_identifier() {
    for (arguments, allowed) in [
        (json!({"bundle_id":"com.example.Notes"}), true),
        (json!({"bundle_id":"app"}), false),
        (json!({"bundle_id":"a..b"}), false),
        (
            json!({"bundle_id":"com.example.Notes","device":"other"}),
            false,
        ),
        (json!({"bundle_id":"a.b;"}), false),
        (json!({"bundle_id":"a.b/"}), false),
        (json!({"buildId":1}), false),
    ] {
        let request = Request {
            tool: "clear_app_data".into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        assert_eq!(request.operation().is_some(), allowed);
        assert_eq!(request.build_id(), None);
    }
}

#[derive(Default)]
struct Mac {
    watching_off: bool,
    releases: AtomicUsize,
    preparing: Notify,
    booting: Notify,
    booted: Notify,
    refuse: AtomicBool,
    slow_claim: AtomicBool,
    finish_claim: Notify,
    slow_renew: AtomicBool,
    finish_renew: Notify,
    slow_release: AtomicBool,
    releasing: Notify,
    finish_release: Notify,
    released: Notify,
    capturing: Notify,
    static_image: AtomicBool,
    sent_frames: AtomicUsize,
    revoked: AtomicBool,
    delayed: AtomicBool,
    takeover: AtomicBool,
    slow_tree: AtomicBool,
    reading: Notify,
    finish_read: Notify,
    /// The device stopped by itself.
    stopped: AtomicBool,
    /// Refuses to save the device.
    keeps: AtomicBool,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl DeviceAgent for Mac {
    fn allows_watching(&self) -> bool {
        !self.watching_off
    }

    async fn claim(&self) -> Result<(), ClaimError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ClaimError::Waiting(Admission::Capacity));
        }
        if self.slow_claim.load(Ordering::SeqCst) {
            self.preparing.notify_one();
            self.finish_claim.notified().await;
        }
        Ok(())
    }

    async fn renew(&self) -> bool {
        if self.slow_renew.load(Ordering::SeqCst) {
            self.finish_renew.notified().await;
        }
        !self.revoked.load(Ordering::SeqCst)
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        self.capturing.notify_one();
        if self.delayed.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.takeover.load(Ordering::SeqCst) {
            self.revoked.store(true, Ordering::SeqCst);
        }
        if self.static_image.load(Ordering::SeqCst) {
            if self.sent_frames.load(Ordering::SeqCst) != 0 {
                return None;
            }
            let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
            png.resize(45, 0);
            png.extend(b"\0\0\0\0IEND\xaeB`\x82");
            return Some(png);
        }
        Some(b"not a png".to_vec())
    }

    fn frame_sent(&self) {
        self.sent_frames.fetch_add(1, Ordering::SeqCst);
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if request.tool == "tap" {
            self.reading.notify_one();
            self.finish_read.notified().await;
            return if self.stopped() {
                Reply::Failed {
                    message: "The device is not running.".into(),
                }
            } else {
                Reply::Done { text: "ok".into() }
            };
        }
        if request.tool == "boot_device" {
            self.booting.notify_one();
            self.booted.notified().await;
            return Reply::Done {
                text: "booted".into(),
            };
        }
        if request.tool == SAVE_BASELINE {
            return if self.keeps.load(Ordering::SeqCst) {
                Reply::Failed {
                    message: SAVE_NAME.into(),
                }
            } else {
                Reply::Done {
                    text: SAVE_BEGAN.into(),
                }
            };
        }
        assert_eq!(request.tool, "query_ui_tree");
        self.reading.notify_one();
        if self.slow_tree.load(Ordering::SeqCst) {
            self.finish_read.notified().await;
        }
        if self.takeover.load(Ordering::SeqCst) {
            self.revoked.store(true, Ordering::SeqCst);
        }
        Reply::Done {
            text: "tree".into(),
        }
    }

    async fn install(&self, _: &build::Staged, _: CancellationToken) -> Reply {
        panic!("unexpected installation")
    }

    async fn release(&self) {
        self.releases.fetch_add(1, Ordering::SeqCst);
        if self.slow_release.load(Ordering::SeqCst) {
            self.revoked.store(true, Ordering::SeqCst);
            self.releasing.notify_one();
            self.finish_release.notified().await;
        }
        self.released.notify_one();
    }
}

async fn connect() -> (DuplexStream, Arc<Mac>) {
    connect_to(Mac::default()).await
}

async fn connect_to(mac: Mac) -> (DuplexStream, Arc<Mac>) {
    let mac = Arc::new(mac);
    let (mut client, host) = duplex(4096);
    tokio::spawn(serve(host, mac.clone(), false));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    (client, mac)
}

async fn request(client: &mut DuplexStream, tool: &str) {
    send(client, &json!({"tool":tool,"arguments":{}}), MAX_REQUEST)
        .await
        .unwrap();
}

async fn reply(client: &mut DuplexStream) -> Reply {
    receive(client, MAX_REPLY).await.unwrap()
}

async fn share(client: &mut DuplexStream) {
    request(client, SHARE).await;
    assert!(matches!(reply(client).await, Reply::WatchEnabled));
}

async fn released(mac: &Mac) {
    tokio::task::yield_now().await;
    assert_eq!(mac.releases.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_watch_cannot_keep_an_idle_hold_alive_but_device_actions_can() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    advance(IDLE - Duration::from_secs(1)).await;
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
    let last_action = Instant::now();
    for _ in 0..3 {
        advance(Duration::from_secs(90)).await;
        request(&mut client, FRAME).await;
        assert_eq!(client.read_u32().await.unwrap(), 0);
    }
    advance(Duration::from_secs(29)).await;
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    assert!(
        timeout(Duration::from_secs(2), client.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(last_action.elapsed(), IDLE);
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_that_keeps_nothing_is_neither_shared_nor_recorded_and_goes_on() {
    let mac = Arc::new(Mac::default());
    let (mut client, host) = duplex(4096);
    let terms = Terms {
        keep_nothing: true,
        ..Terms::default()
    };
    tokio::spawn(serve_on(host, mac.clone(), terms));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    for tool in [SHARE, VIDEO_START, SAVE_BASELINE] {
        request(&mut client, tool).await;
        assert!(
            matches!(
                reply(&mut client).await,
                Reply::Failed { message } if message == NOTHING_KEPT
            ),
            "{tool}"
        );
    }
    // What goes to the caller alone still does.
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
}

async fn save(client: &mut DuplexStream) {
    let request = json!({"tool":SAVE_BASELINE,"arguments":{"name":"shop@1","save":"5f2a"}});
    send(client, &request, MAX_REQUEST).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_save_that_began_ends_the_hold_and_a_refused_one_does_not() {
    let (mut client, mac) = connect().await;
    mac.keeps.store(true, Ordering::SeqCst);
    save(&mut client).await;
    let Reply::Failed { message } = reply(&mut client).await else {
        panic!("the save was not refused");
    };
    assert_eq!(
        crate::refusal::Code::of_sentence(&message),
        Some(crate::refusal::Code::BaselineSaveRefused)
    );
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);

    mac.keeps.store(false, Ordering::SeqCst);
    save(&mut client).await;
    assert!(matches!(reply(&mut client).await, Reply::Done { text } if text == SAVE_BEGAN));
    assert!(matches!(reply(&mut client).await, Reply::Released));
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    assert_eq!(mac.releases.load(Ordering::SeqCst), 1);
}

#[test]
fn a_save_names_one_version_and_nothing_else() {
    let whole = json!({"name":"shop@1","save":"5f2a"});
    assert!(asked(SAVE_BASELINE, whole).is_some());
    assert!(asked(SAVE_BASELINE, json!({"name":"shop@1"})).is_some());
    for bad in [
        json!({}),
        json!({"name":"shop"}),
        json!({"name":"../shop@1"}),
        json!({"name":"shop@1","save":"a/b"}),
        json!({"name":"shop@1","save":1}),
        json!({"name":"shop@1","device":"other"}),
    ] {
        assert!(asked(SAVE_BASELINE, bad.clone()).is_none(), "{bad}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_mac_without_live_views_refuses_one_and_keeps_the_hold() {
    let (mut client, mac) = connect_to(Mac {
        watching_off: true,
        ..Default::default()
    })
    .await;
    for _ in 0..2 {
        request(&mut client, SHARE).await;
        assert!(matches!(
            reply(&mut client).await,
            Reply::Failed { message } if message == WATCHING_OFF
        ));
    }
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    // Being refused is no use of the device: the hold still ends when idle.
    let last_action = Instant::now();
    advance(IDLE - Duration::from_secs(1)).await;
    request(&mut client, SHARE).await;
    assert!(matches!(reply(&mut client).await, Reply::Failed { .. }));
    assert!(
        timeout(Duration::from_secs(2), client.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(last_action.elapsed(), IDLE);
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn only_a_complete_watch_write_can_suppress_the_next_static_frame() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    request(&mut client, FRAME).await;
    assert_eq!(client.read_u32().await.unwrap(), 0); // malformed
    mac.static_image.store(true, Ordering::SeqCst);
    assert!(mac.frame().await.is_some()); // local video geometry
    mac.delayed.store(true, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    assert_eq!(client.read_u32().await.unwrap(), 0); // timeout
    assert_eq!(mac.sent_frames.load(Ordering::SeqCst), 0);
    mac.delayed.store(false, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    let size = client.read_u32().await.unwrap();
    assert_eq!(size, 57);
    let mut bytes = [0; 57];
    client.read_exact(&mut bytes).await.unwrap();
    assert!(crate::watch::valid_frame(&bytes));
    request(&mut client, FRAME).await;
    assert_eq!(client.read_u32().await.unwrap(), 0); // unchanged
    assert_eq!(mac.sent_frames.load(Ordering::SeqCst), 1);
    drop(client);
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn slow_capture_does_not_break_the_next_command_or_release_twice() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    mac.delayed.store(true, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    mac.capturing.notified().await;
    let start = Instant::now();
    assert_eq!(client.read_u32().await.unwrap(), 0);
    assert_eq!(start.elapsed(), Duration::from_secs(2));
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { text } if text == "tree"));
    request(&mut client, "disconnect_device").await;
    assert!(matches!(reply(&mut client).await, Reply::Released));
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn closing_during_capture_cancels_it_without_waiting_for_the_timeout() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    mac.delayed.store(true, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    mac.capturing.notified().await;
    let start = Instant::now();
    drop(client);
    tokio::task::yield_now().await;
    released(&mac).await;
    assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn losing_the_hold_during_a_tree_read_withholds_the_response() {
    let (mut client, mac) = connect().await;
    mac.takeover.store(true, Ordering::SeqCst);
    request(&mut client, "query_ui_tree").await;
    assert!(client.read_u8().await.is_err());
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn losing_the_hold_during_capture_sends_no_bytes() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    mac.takeover.store(true, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    assert!(client.read_u8().await.is_err());
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn reserved_requests_need_an_explicit_handshake_and_never_run_as_tools() {
    let (mut client, mac) = connect().await;
    for tool in [FRAME, ACTIVITY] {
        request(&mut client, tool).await;
        assert!(matches!(reply(&mut client).await, Reply::Failed { .. }));
    }
    share(&mut client).await;
    request(&mut client, SHARE).await;
    assert!(matches!(reply(&mut client).await, Reply::Failed { .. }));
    send(
        &mut client,
        &json!({"tool":FRAME,"arguments":{"device":"other"}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(reply(&mut client).await, Reply::Failed { .. }));
    assert!(
        timeout(Duration::from_millis(1), mac.capturing.notified())
            .await
            .is_err()
    );
    request(&mut client, FRAME).await;
    assert_eq!(client.read_u32().await.unwrap(), 0);
    mac.capturing.notified().await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_release_is_not_interrupted_or_repeated_by_renewal() {
    let (mut client, mac) = connect().await;
    mac.slow_release.store(true, Ordering::SeqCst);
    request(&mut client, "disconnect_device").await;
    mac.releasing.notified().await;
    advance(Duration::from_secs(4)).await;
    tokio::task::yield_now().await;
    mac.finish_release.notify_one();
    assert!(matches!(reply(&mut client).await, Reply::Released));
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn aborting_the_circuit_during_release_does_not_repeat_provider_cleanup() {
    let mac = Arc::new(Mac::default());
    mac.slow_release.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let task = tokio::spawn(serve(host, mac.clone(), false));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    request(&mut client, "disconnect_device").await;
    mac.releasing.notified().await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    mac.finish_release.notify_one();
    mac.released.notified().await;
    released(&mac).await;
    assert!(client.read_u8().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_release_timeout_never_claims_success_or_aborts_cleanup() {
    let (mut client, mac) = connect().await;
    mac.slow_release.store(true, Ordering::SeqCst);
    request(&mut client, "disconnect_device").await;
    mac.releasing.notified().await;
    let start = Instant::now();
    assert!(
        timeout(Duration::from_secs(6), client.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(start.elapsed(), Duration::from_secs(5));
    mac.finish_release.notify_one();
    timeout(Duration::from_secs(1), mac.released.notified())
        .await
        .unwrap();
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn disconnect_interrupts_provider_preparation_without_waiting_for_claim_timeout() {
    for disconnect in [true, false] {
        let mac = Arc::new(Mac::default());
        mac.slow_claim.store(true, Ordering::SeqCst);
        let (client, host) = duplex(4096);
        let task = tokio::spawn(serve(host, mac.clone(), false));
        mac.preparing.notified().await;
        let start = Instant::now();
        if disconnect {
            drop(client);
        }
        task.await.unwrap();
        assert_eq!(
            start.elapsed(),
            if disconnect {
                Duration::ZERO
            } else {
                Duration::from_secs(10)
            }
        );
        released(&mac).await;
    }
}

mod lease_receipt;
mod provider;
mod restart;

#[tokio::test(start_paused = true)]
async fn stalled_writes_do_not_keep_a_provider_alive() {
    for stage in ["ready", "refused", "share", "invalid", "frame", "released"] {
        let mac = Arc::new(Mac::default());
        mac.refuse.store(stage == "refused", Ordering::SeqCst);
        // The peer accepts only one byte of the length prefix at a time.
        let (mut client, host) = duplex(1);
        let task = tokio::spawn(serve(host, mac.clone(), false));
        if !matches!(stage, "ready" | "refused") {
            assert!(matches!(reply(&mut client).await, Reply::Ready));
            match stage {
                "share" => request(&mut client, SHARE).await,
                "invalid" => request(&mut client, FRAME).await,
                "frame" => {
                    share(&mut client).await;
                    request(&mut client, FRAME).await;
                }
                "released" => request(&mut client, "disconnect_device").await,
                _ => unreachable!(),
            }
        }
        client.read_u8().await.unwrap();
        timeout(Duration::from_secs(16), task)
            .await
            .unwrap_or_else(|_| panic!("blocked at {stage}"))
            .unwrap();
        released(&mac).await;
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_watch_output_cannot_extend_the_idle_deadline() {
    let mac = Arc::new(Mac::default());
    let (mut client, host) = duplex(1);
    let task = tokio::spawn(serve(host, mac.clone(), false));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    share(&mut client).await;
    advance(IDLE - Duration::from_secs(1)).await;
    request(&mut client, FRAME).await;
    client.read_u8().await.unwrap();
    timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn watch_cannot_resume_a_partial_header_at_idle_expiry() {
    let mac = Arc::new(Mac::default());
    mac.static_image.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(1);
    tokio::spawn(serve(host, mac.clone(), false));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    share(&mut client).await;
    advance(IDLE - Duration::from_secs(1)).await;
    request(&mut client, FRAME).await;
    // Free one byte of capacity but do not poll the writer until expiry.
    client.read_u8().await.unwrap();
    advance(Duration::from_secs(1)).await;
    assert!(client.read_u8().await.is_err(), "continued expired header");
    released(&mac).await;
    assert_eq!(mac.sent_frames.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn watch_cannot_reply_when_renewal_becomes_ready_at_idle_expiry() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    advance(IDLE - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    request(&mut client, FRAME).await;
    mac.capturing.notified().await;
    // Queue a successful ownership check, then resume the task at expiry.
    mac.finish_renew.notify_one();
    advance(Duration::from_secs(1)).await;
    assert!(client.read_u8().await.is_err(), "late Watch reply");
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn buffered_command_cannot_restart_an_expired_hold() {
    let mac = Arc::new(Mac::default());
    // This fake sets revoked when the tree query actually runs.
    mac.takeover.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    tokio::select! {
        biased;
        _ = &mut serving => panic!("provider ended early"),
        _ = std::future::ready(()) => {}
    }
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    // Queue input without polling the provider until both the data and
    // the exact deadline are ready on the same turn.
    request(&mut client, "query_ui_tree").await;
    advance(IDLE).await;
    timeout(Duration::from_secs(1), serving).await.unwrap();
    assert!(!mac.revoked.load(Ordering::SeqCst));
    released(&mac).await;
}

#[test]
fn only_boot_gets_a_cold_start_budget_inside_the_relay_and_client_deadlines() {
    for tool in ["boot_device", "install_app", "tap", "boot_device_extra"] {
        let request = Request {
            tool: tool.into(),
            arguments: Map::new(),
        };
        let seconds = if tool == "boot_device" { 360 } else { 180 };
        assert_eq!(
            request.operation_limit(START_SECONDS),
            Duration::from_secs(seconds)
        );
        assert_eq!(
            request.host_reply_limit(START_SECONDS),
            Duration::from_secs(seconds + 15)
        );
        if tool == "boot_device" {
            assert_eq!(
                request.boot_client_limit(START_SECONDS),
                Duration::from_secs(400)
            );
        }
        // A Mac whose starts may take longer says so; nothing else waits longer for it.
        let longer = if tool == "boot_device" { 900 } else { 180 };
        assert_eq!(request.operation_limit(900), Duration::from_secs(longer));
        // Neither less than today nor without an end.
        assert_eq!(request.operation_limit(1), Duration::from_secs(seconds));
        let most = if tool == "boot_device" {
            MAX_START_SECONDS
        } else {
            180
        };
        assert_eq!(request.operation_limit(u64::MAX), Duration::from_secs(most));
    }
}

#[tokio::test(start_paused = true)]
async fn cold_boot_can_outlast_idle_but_still_requires_ownership_and_has_a_deadline() {
    for outcome in ["finish", "revoked", "stalled"] {
        let (mut client, mac) = connect().await;
        request(&mut client, "boot_device").await;
        mac.booting.notified().await;
        advance(Duration::from_secs(301)).await;
        tokio::task::yield_now().await;
        assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
        match outcome {
            "finish" => {
                mac.booted.notify_one();
                assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
                drop(client);
            }
            "revoked" => {
                mac.revoked.store(true, Ordering::SeqCst);
                advance(Duration::from_secs(4)).await;
            }
            _ => advance(Duration::from_secs(60)).await,
        }
        timeout(Duration::from_secs(1), mac.released.notified())
            .await
            .unwrap();
        released(&mac).await;
    }
}

// Drive the server by hand so provider completion and timeout are both
// observable on its next poll, independent of the runtime's scheduling.
async fn poll_once(mut serving: std::pin::Pin<&mut impl Future<Output = ()>>) {
    tokio::select! {
        biased;
        _ = &mut serving => panic!("provider ended early"),
        _ = std::future::ready(()) => {}
    }
}

#[tokio::test(start_paused = true)]
async fn provider_deadline_rejects_late_claim() {
    let mac = Arc::new(Mac::default());
    mac.slow_claim.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    poll_once(serving.as_mut()).await;
    advance(Duration::from_secs(10)).await;
    mac.finish_claim.notify_one();
    tokio::select! {
        biased;
        _ = serving => {}
        _ = std::future::ready(()) => panic!("accepted expired claim"),
    }
    assert!(client.read_u8().await.is_err());
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn provider_deadline_rejects_late_boot() {
    let mac = Arc::new(Mac::default());
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    poll_once(serving.as_mut()).await;
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    request(&mut client, "boot_device").await;
    poll_once(serving.as_mut()).await;
    mac.booting.notified().await;
    advance(Duration::from_secs(360)).await;
    mac.booted.notify_one();
    timeout(Duration::from_secs(1), serving).await.unwrap();
    assert!(client.read_u8().await.is_err());
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn provider_deadline_rejects_late_release() {
    let mac = Arc::new(Mac::default());
    mac.slow_release.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    poll_once(serving.as_mut()).await;
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    request(&mut client, "disconnect_device").await;
    poll_once(serving.as_mut()).await;
    mac.releasing.notified().await;
    advance(Duration::from_secs(5)).await;
    mac.finish_release.notify_one();
    mac.released.notified().await;
    serving.await;
    assert!(client.read_u8().await.is_err());
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn provider_deadline_fences_buffered_input_on_late_renewal() {
    let mac = Arc::new(Mac::default());
    mac.slow_renew.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    poll_once(serving.as_mut()).await;
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    advance(RENEW_INTERVAL).await;
    poll_once(serving.as_mut()).await;
    advance(RENEWAL_LIMIT).await;
    mac.finish_renew.notify_one();
    request(&mut client, "boot_device").await;
    timeout(Duration::from_secs(1), serving).await.unwrap();
    assert!(
        timeout(Duration::from_millis(1), mac.booting.notified())
            .await
            .is_err()
    );
    released(&mac).await;
}

#[tokio::test]
async fn provider_deadline_checks_both_sides_of_a_poll() {
    let expired = with_deadline(Duration::ZERO, async { panic!("expired work was polled") });
    assert_eq!(expired.await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    let late = with_deadline(Duration::from_millis(5), async {
        std::thread::sleep(Duration::from_millis(20));
        "private result"
    });
    assert_eq!(late.await.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test(start_paused = true)]
async fn boot_loss_distinguishes_stalled_renewal_denial_and_peer_exit() {
    for expected in [
        SessionEnd::RenewalTimeout,
        SessionEnd::RenewalDenied,
        SessionEnd::PeerDuringCall,
    ] {
        let (mut client, mut host) = duplex(4096);
        let mac = Mac::default();
        mac.slow_renew
            .store(expected == SessionEnd::RenewalTimeout, Ordering::SeqCst);
        mac.revoked
            .store(expected == SessionEnd::RenewalDenied, Ordering::SeqCst);
        let mut trace = local::LeaseTrace::default();
        let session = run_claimed(&mut host, &mac, Terms::default(), &mut trace);
        let driver = async {
            assert!(matches!(reply(&mut client).await, Reply::Ready));
            request(&mut client, "boot_device").await;
            mac.booting.notified().await;
            if expected == SessionEnd::PeerDuringCall {
                client.shutdown().await.unwrap();
            }
        };
        let start = Instant::now();
        let (end, ()) = tokio::join!(session, driver);
        assert_eq!(end, expected);
        let after = match expected {
            SessionEnd::RenewalTimeout => RENEW_INTERVAL + RENEWAL_LIMIT,
            SessionEnd::RenewalDenied => RENEW_INTERVAL,
            _ => Duration::ZERO,
        };
        assert_eq!(start.elapsed(), after);
    }
}

#[tokio::test(start_paused = true)]
async fn the_hold_ends_after_the_idle_time_the_hub_asked_for() {
    for idle in [Duration::from_secs(60), Duration::from_secs(1800)] {
        let (mut client, mut host) = duplex(4096);
        let mac = Mac::default();
        let mut trace = local::LeaseTrace::default();
        let terms = Terms {
            idle,
            ..Terms::default()
        };
        let session = run_claimed(&mut host, &mac, terms, &mut trace);
        let driver = async {
            assert!(matches!(reply(&mut client).await, Reply::Ready));
            // A device action keeps the hold for the same time again.
            advance(idle - Duration::from_secs(1)).await;
            request(&mut client, "query_ui_tree").await;
            assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
        };
        let start = Instant::now();
        let (end, ()) = tokio::join!(session, driver);
        assert_eq!(end, SessionEnd::SessionTimeout, "{idle:?}");
        assert_eq!(
            start.elapsed(),
            idle * 2 - Duration::from_secs(1),
            "{idle:?}"
        );
    }
}

// On a hosted runner pinned near 100% CPU, the provider answered an ownership check after
// 1.9 s but the circuit's task was not polled again until 5.5 s, and the Mac gave up a hold
// nobody else wanted. Drive the server by hand to leave an answered check unpolled.
#[tokio::test(start_paused = true)]
async fn a_busy_mac_keeps_its_hold_when_an_answered_renewal_is_polled_late() {
    let mac = Arc::new(Mac::default());
    mac.slow_renew.store(true, Ordering::SeqCst);
    let (mut client, host) = duplex(4096);
    let mut serving = Box::pin(serve(host, mac.clone(), false));
    poll_once(serving.as_mut()).await;
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    advance(RENEW_INTERVAL).await;
    poll_once(serving.as_mut()).await;
    advance(Duration::from_millis(1900)).await;
    mac.finish_renew.notify_one();
    mac.slow_renew.store(false, Ordering::SeqCst);
    advance(Duration::from_millis(3600)).await;
    request(&mut client, "query_ui_tree").await;
    let answer = tokio::select! {
        biased;
        _ = &mut serving => panic!("the Mac ended a hold it still had"),
        answer = reply(&mut client) => answer,
    };
    assert!(matches!(answer, Reply::Done { text } if text == "tree"));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    request(&mut client, "disconnect_device").await;
    let (_, answer) = tokio::join!(serving, reply(&mut client));
    assert!(matches!(answer, Reply::Released));
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_provider_that_stops_answering_still_ends_the_hold_in_bounded_time() {
    let (mut client, mac) = connect().await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    let start = Instant::now();
    assert!(client.read_u8().await.is_err());
    assert_eq!(start.elapsed(), RENEW_INTERVAL + RENEWAL_LIMIT);
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_ownership_check_after_a_read_delays_the_reply_but_keeps_the_hold() {
    let (mut client, mac) = connect().await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    let start = Instant::now();
    request(&mut client, "query_ui_tree").await;
    mac.reading.notified().await;
    tokio::task::yield_now().await;
    // Longer than the old four-second fence, shorter than a provider that is gone.
    advance(Duration::from_millis(5500)).await;
    tokio::task::yield_now().await;
    mac.slow_renew.store(false, Ordering::SeqCst);
    mac.finish_renew.notify_waiters();
    assert!(matches!(reply(&mut client).await, Reply::Done { text } if text == "tree"));
    assert_eq!(start.elapsed(), Duration::from_millis(5500));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    request(&mut client, "disconnect_device").await;
    assert!(matches!(reply(&mut client).await, Reply::Released));
    released(&mac).await;
}

/// The hub ends a hold by closing the relay. A read waiting for a slow ownership check must see
/// that at once, or the Mac keeps the device from its next holder for as long as the check takes.
#[tokio::test(start_paused = true)]
async fn the_hub_ending_the_hold_during_a_reads_check_releases_the_device_at_once() {
    let (mut client, mac) = connect().await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    let start = Instant::now();
    request(&mut client, "query_ui_tree").await;
    mac.reading.notified().await;
    tokio::task::yield_now().await;
    advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    drop(client);
    released(&mac).await;
    assert_eq!(start.elapsed(), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn a_read_near_its_limit_still_settles_inside_the_hubs_reply_window() {
    let tree = Request {
        tool: "query_ui_tree".into(),
        arguments: Map::new(),
    };
    assert!(
        tree.operation_limit(START_SECONDS) + READ_FENCE_AFTER_LIMIT
            < tree.host_reply_limit(START_SECONDS)
    );
    let (mut client, mac) = connect().await;
    mac.slow_tree.store(true, Ordering::SeqCst);
    let start = Instant::now();
    request(&mut client, "query_ui_tree").await;
    mac.reading.notified().await;
    advance(tree.operation_limit(START_SECONDS) - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    mac.finish_read.notify_one();
    assert!(client.read_u8().await.is_err(), "unconfirmed tree sent");
    assert_eq!(
        start.elapsed(),
        tree.operation_limit(START_SECONDS) + READ_FENCE_AFTER_LIMIT
    );
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_frame_check_withholds_the_picture_but_keeps_the_hold() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    mac.static_image.store(true, Ordering::SeqCst);
    mac.slow_renew.store(true, Ordering::SeqCst);
    let start = Instant::now();
    request(&mut client, FRAME).await;
    assert_eq!(
        client.read_u32().await.unwrap(),
        0,
        "unconfirmed picture sent"
    );
    assert_eq!(start.elapsed(), FRAME_LIMIT);
    // The hub waits five seconds for a frame and ends the hold when none comes.
    assert!(FRAME_CAPTURE_LIMIT < FRAME_LIMIT);
    assert!(FRAME_LIMIT + Duration::from_secs(2) <= Duration::from_secs(5));
    assert_eq!(mac.sent_frames.load(Ordering::SeqCst), 0);
    // The provider catches up: the next frame is confirmed and sent.
    mac.slow_renew.store(false, Ordering::SeqCst);
    mac.finish_renew.notify_waiters();
    request(&mut client, FRAME).await;
    let size = client.read_u32().await.unwrap() as usize;
    let mut bytes = vec![0; size];
    client.read_exact(&mut bytes).await.unwrap();
    assert!(crate::watch::valid_frame(&bytes));
    assert_eq!(mac.sent_frames.load(Ordering::SeqCst), 1);
    request(&mut client, "query_ui_tree").await;
    assert!(matches!(reply(&mut client).await, Reply::Done { text } if text == "tree"));
    assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
    request(&mut client, "disconnect_device").await;
    assert!(matches!(reply(&mut client).await, Reply::Released));
    released(&mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_watched_provider_that_stops_answering_still_ends_the_hold_in_bounded_time() {
    let (mut client, mac) = connect().await;
    share(&mut client).await;
    mac.slow_renew.store(true, Ordering::SeqCst);
    let start = Instant::now();
    let mut withheld = 0;
    loop {
        request(&mut client, FRAME).await;
        match client.read_u32().await {
            Ok(0) => withheld += 1,
            Ok(size) => panic!("sent an unconfirmed {size}-byte frame"),
            Err(_) => break,
        }
    }
    assert!(withheld > 1);
    assert_eq!(start.elapsed(), RENEW_INTERVAL + RENEWAL_LIMIT);
    released(&mac).await;
}

#[test]
fn fleet_launch_variables_are_scoped_to_a_single_explicit_restart() {
    let launch = |env: Value, restart: bool| {
        let args =
            json!({"bundle_id":"com.example.Notes","environment":env,"terminate_running":restart});
        Request {
            tool: "launch_app".into(),
            arguments: args.as_object().unwrap().clone(),
        }
        .operation()
    };
    let safe = json!({"APP_MODE":"demo","QA_ATTEMPT":2,"APP_BANNER":true});
    let (_, args) = launch(safe.clone(), true).unwrap();
    assert_eq!(args["environment"], safe);
    assert!(launch(safe, false).is_none());
    for bad in [
        json!({}),
        json!({"APP_MODE":null}),
        json!({"APP_MODE":["demo"]}),
        json!({"APP_MODE":"bad\0field"}),
        json!({"PATH":"other"}),
        json!({"APP_":"empty"}),
        json!({"QA_BAD=NAME":"invalid"}),
        json!({"APP_MODE":"a".repeat(4097)}),
        json!({"QA_MODE":true,"HOME":"other"}),
    ] {
        assert!(launch(bad, true).is_none());
    }
}

fn asked(tool: &str, arguments: Value) -> Option<(&'static str, Map<String, Value>)> {
    Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    }
    .operation()
}

#[test]
fn a_held_device_opens_links_and_ends_apps_only_with_valid_arguments() {
    assert!(asked("open_url", json!({"url":"example://open?x=1"})).is_some());
    assert!(asked("open_url", json!({"url":"https://example.com/a"})).is_some());
    for url in [
        json!("no scheme"),
        json!("1bad:thing"),
        json!("a b:c"),
        json!("example://x\u{7}"),
        json!(format!("example://{}", "a".repeat(2100))),
        json!(5),
    ] {
        assert!(asked("open_url", json!({ "url": url })).is_none(), "{url}");
    }
    assert!(asked("open_url", json!({"url":"example://x","device":"other"})).is_none());
    assert!(asked("terminate_app", json!({"bundle_id":"com.example.Notes"})).is_some());
    for arguments in [
        json!({"bundle_id":"Notes"}),
        json!({"bundle_id":"com.example.Notes","device":"other"}),
        json!({"bundle_id":"../x.y"}),
        json!({}),
    ] {
        assert!(
            asked("terminate_app", arguments.clone()).is_none(),
            "{arguments}"
        );
    }
}

#[test]
fn a_launch_wait_is_between_one_and_one_hundred_twenty_seconds_and_fits_every_deadline_above_it() {
    for seconds in [1, 30, 120] {
        assert!(
            asked(
                "launch_app",
                json!({"bundle_id":"com.example.Notes","wait_seconds":seconds})
            )
            .is_some()
        );
    }
    for seconds in [json!(0), json!(121), json!(-1), json!("5"), json!(1.5)] {
        assert!(
            asked(
                "launch_app",
                json!({"bundle_id":"com.example.Notes","wait_seconds":seconds})
            )
            .is_none(),
            "{seconds}"
        );
    }
    let launch = Request {
        tool: "launch_app".into(),
        arguments: json!({"bundle_id":"com.example.Notes","wait_seconds":120})
            .as_object()
            .unwrap()
            .clone(),
    };
    // The Mac's own limit leaves room for starting the app, the hub waits longer than the Mac,
    // and the client waits longer than the hub.
    assert!(launch.operation_limit(START_SECONDS) >= Duration::from_secs(120 + 30));
    assert!(launch.host_reply_limit(START_SECONDS) > launch.operation_limit(START_SECONDS));
    assert!(launch.host_reply_limit(START_SECONDS) < Duration::from_secs(200));
}

#[test]
fn a_place_inside_an_element_is_allowed_on_every_touch() {
    for (tool, arguments) in [
        ("tap", json!({"ref":"@e1","at":[0.5,0.5]})),
        ("tap", json!({"label":"Volume","at":[1,0.5]})),
        ("tap", json!({"ref":"@e1","at":[0.5,0.5],"holdMs":900})),
        ("double_tap", json!({"ref":"@e1","at":[0.1,0.9]})),
    ] {
        assert!(
            asked(tool, arguments.clone()).is_some(),
            "{tool} {arguments}"
        );
    }
}

fn app_request(tool: &str, arguments: Value) -> Request {
    Request {
        tool: tool.into(),
        arguments: arguments.as_object().unwrap().clone(),
    }
}

#[test]
fn a_mac_without_app_control_is_refused_before_anything_reaches_it() {
    for (tool, arguments) in [
        ("open_url", json!({"url":"example://open"})),
        ("terminate_app", json!({"bundle_id":"com.example.Notes"})),
        ("tap", json!({"ref":"@e1","at":[0.5,0.5]})),
        ("double_tap", json!({"ref":"@e1","at":[0.5,0.5]})),
        (
            "launch_app",
            json!({"bundle_id":"com.example.Notes","wait_seconds":60}),
        ),
    ] {
        let mut asked = app_request(tool, arguments.clone());
        assert_eq!(
            asked.app_control_refusal(false),
            Some(crate::protocol::APP_CONTROL_STEP_REFUSED),
            "{tool}"
        );
        assert_eq!(asked.app_control_refusal(true), None, "{tool}");
    }
    let mut flow = app_request("check_flow", json!({"appControl":true}));
    assert_eq!(
        flow.app_control_refusal(false),
        Some(crate::protocol::APP_CONTROL_FLOW_REFUSED)
    );
    // The flag is the hub's alone, so it is gone before the Mac sees the request.
    assert!(flow.arguments.is_empty());
    let mut flow = app_request("check_flow", json!({"appControl":true,"requiresIos":true}));
    assert_eq!(flow.app_control_refusal(true), None);
    assert_eq!(json!(flow.arguments), json!({"requiresIos":true}));
}

#[test]
fn requests_that_need_no_app_control_pass_an_older_mac() {
    for (tool, arguments) in [
        ("tap", json!({"ref":"@e1"})),
        ("launch_app", json!({"bundle_id":"com.example.Notes"})),
        ("check_flow", json!({})),
        ("check_flow", json!({"appControl":false})),
        ("describe_ui", json!({})),
    ] {
        assert_eq!(
            app_request(tool, arguments).app_control_refusal(false),
            None,
            "{tool}"
        );
    }
}

#[test]
fn a_mac_that_cannot_cut_a_network_is_refused_before_anything_reaches_it() {
    let mut flow = app_request("check_flow", json!({"network":true}));
    assert_eq!(flow.network_refusal(false), Some(NETWORK_TOO_OLD));
    let mut flow = app_request("check_flow", json!({"network":true,"requiresIos":true}));
    assert_eq!(flow.network_refusal(true), None);
    // The flag is the hub's alone, so it is gone before the Mac sees the request.
    assert_eq!(json!(flow.arguments), json!({"requiresIos":true}));
    let mut step = app_request(FLOW_NETWORK, json!({"offline":true}));
    assert_eq!(step.network_refusal(false), Some(NETWORK_TOO_OLD));
    assert_eq!(step.network_refusal(true), None);
    assert_eq!(step.flow_network(), Some(Some(true)));
    for (tool, arguments) in [
        ("check_flow", json!({})),
        ("check_flow", json!({"network":false})),
        ("tap", json!({"ref":"@e1"})),
    ] {
        assert_eq!(app_request(tool, arguments).network_refusal(false), None);
    }
}

#[test]
fn a_network_request_is_a_check_or_one_state() {
    let read = |arguments| app_request(FLOW_NETWORK, arguments).flow_network();
    assert_eq!(read(json!({})), Some(None));
    assert_eq!(read(json!({"offline":false})), Some(Some(false)));
    for arguments in [
        json!({"offline":"true"}),
        json!({"online":true}),
        json!({"offline":true,"device":"other"}),
    ] {
        assert_eq!(read(arguments), None);
    }
    // It is no step an agent may call by itself.
    assert!(asked(FLOW_NETWORK, json!({"offline":true})).is_none());
    assert_eq!(app_request("tap", json!({})).flow_network(), None);
}

#[test]
fn a_file_address_is_never_a_link_for_a_held_device() {
    for url in [
        "file:///etc/hosts",
        "FILE:/etc/hosts",
        "File:///private/x",
        "fIlE://host/a",
    ] {
        assert!(is_file_url(url), "{url}");
        assert!(asked("open_url", json!({"url": url})).is_none(), "{url}");
    }
    for url in ["https://example.com/file:", "example://open", "profile://x"] {
        assert!(!is_file_url(url), "{url}");
    }
}

/// The answer that ends a hold whose device stopped by itself.
async fn told_of_the_stop(client: &mut DuplexStream, mac: &Mac) {
    let Reply::Failed { message } = reply(client).await else {
        panic!("the holder was not told");
    };
    assert_eq!(message, DEVICE_STOPPED);
    assert_eq!(
        crate::refusal::Code::of_sentence(&message),
        Some(crate::refusal::Code::DeviceStopped)
    );
    mac.released.notified().await;
    assert_eq!(
        client.read(&mut [0]).await.unwrap(),
        0,
        "the hold has ended"
    );
    assert_eq!(mac.releases.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn the_first_request_after_a_device_stopped_by_itself_says_so_and_ends_the_hold_once() {
    for tool in ["query_ui_tree", "tap", "boot_device"] {
        let (mut client, mac) = connect().await;
        mac.stopped.store(true, Ordering::SeqCst);
        // The hold is still there a while after the stop.
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(mac.releases.load(Ordering::SeqCst), 0);
        let arguments = if tool == "tap" {
            json!({"x":1,"y":1})
        } else {
            json!({})
        };
        send(
            &mut client,
            &json!({"tool":tool,"arguments":arguments}),
            MAX_REQUEST,
        )
        .await
        .unwrap();
        told_of_the_stop(&mut client, &mac).await;
        assert_eq!(mac.calls.load(Ordering::SeqCst), 0, "{tool} never ran");
    }
}

#[tokio::test(start_paused = true)]
async fn a_step_under_way_when_the_device_stops_is_answered_once_and_never_repeated() {
    let (mut client, mac) = connect().await;
    send(
        &mut client,
        &json!({"tool":"tap","arguments":{"x":1,"y":1}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    mac.reading.notified().await;
    mac.stopped.store(true, Ordering::SeqCst);
    mac.finish_read.notify_one();
    told_of_the_stop(&mut client, &mac).await;
    assert_eq!(mac.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_read_that_ends_after_the_stop_is_not_passed_on() {
    let (mut client, mac) = connect().await;
    mac.slow_tree.store(true, Ordering::SeqCst);
    request(&mut client, "query_ui_tree").await;
    mac.reading.notified().await;
    mac.stopped.store(true, Ordering::SeqCst);
    mac.finish_read.notify_one();
    told_of_the_stop(&mut client, &mac).await;
    assert_eq!(mac.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_step_that_was_done_before_the_stop_keeps_its_answer() {
    let (mut client, mac) = connect().await;
    send(
        &mut client,
        &json!({"tool":"tap","arguments":{"x":1,"y":1}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    mac.reading.notified().await;
    mac.finish_read.notify_one();
    assert!(matches!(reply(&mut client).await, Reply::Done { .. }));
    mac.stopped.store(true, Ordering::SeqCst);
    request(&mut client, "query_ui_tree").await;
    told_of_the_stop(&mut client, &mac).await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_whose_device_stopped_does_not_wait_for_its_holder_for_ever() {
    // An idle hold of this hub may last half an hour.
    let mac = Arc::new(Mac::default());
    let (mut client, host) = duplex(4096);
    let terms = Terms {
        idle: Duration::from_secs(1800),
        ..Terms::default()
    };
    tokio::spawn(serve_on(host, mac.clone(), terms));
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    mac.stopped.store(true, Ordering::SeqCst);
    let started = Instant::now();
    assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
    let waited = started.elapsed();
    assert!(
        waited >= STOPPED_WAITS && waited <= STOPPED_WAITS + RENEW_INTERVAL * 3,
        "{waited:?}"
    );
    mac.released.notified().await;
    assert_eq!(mac.releases.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_holder_can_still_give_a_stopped_device_back() {
    let (mut client, mac) = connect().await;
    mac.stopped.store(true, Ordering::SeqCst);
    request(&mut client, "disconnect_device").await;
    assert!(matches!(reply(&mut client).await, Reply::Released));
    mac.released.notified().await;
    assert_eq!(mac.releases.load(Ordering::SeqCst), 1);
}
