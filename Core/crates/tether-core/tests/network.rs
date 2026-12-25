//! The `network_*` tools against a scripted network host.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use common::*;
use serde_json::json;
use tether_core::device::with_cancellation;
use tether_core::host::{ActivityOutcome, ApprovalDecision};
use tether_core::model::{DeviceKind, DevicePlatform};
use tether_core::network::fake::FakeNetworkHost;
use tether_core::network::*;
use tether_core::testing::sample_devices;
use tether_core::tools::{Tool, ToolFailure, ToolOutput};
use tokio_util::sync::CancellationToken;

const PHONE: &str = "FAKE-IPHONE";
const REAL_PHONE: &str = "FAKE-PHONE";

const NETWORK_TOOLS: [&str; 8] = [
    "network_start",
    "network_stop",
    "network_status",
    "network_requests",
    "network_request",
    "network_clear",
    "network_export_har",
    "network_set_conditions",
];

/// Request `id` started `id` seconds after a fixed instant.
fn started(id: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000 + id)
}

/// A request on the simulator.
fn http(
    id: u64,
    method: &str,
    url: &str,
    status: Option<u16>,
    media: Option<&str>,
    size: u64,
    millis: Option<u64>,
) -> NetworkRequest {
    http_on(PHONE, id, method, url, status, media, size, millis)
}

#[allow(clippy::too_many_arguments)]
fn http_on(
    device: &str,
    id: u64,
    method: &str,
    url: &str,
    status: Option<u16>,
    media: Option<&str>,
    size: u64,
    millis: Option<u64>,
) -> NetworkRequest {
    let host = url.split('/').nth(2).unwrap_or_default();
    let mut request = NetworkRequest::new(id, device, method, url, host, started(id));
    request.status = status;
    if status.is_some() {
        request.state = NetworkState::Completed;
        request.response_body_size = size;
    }
    if let Some(media) = media {
        request.response_headers = vec![NetworkHeader::new("content-type", media)];
    }
    if let Some(millis) = millis {
        request.finished_at = Some(started(id) + Duration::from_millis(millis));
    }
    request
}

/// Eight requests on the simulator and one on the phone.
fn traffic() -> Vec<NetworkRequest> {
    let api = "https://api.example.com";
    let mut failed = http(
        7,
        "GET",
        &format!("{api}/v1/broken"),
        None,
        None,
        0,
        Some(2000),
    );
    failed.state = NetworkState::Failed("The server closed the connection.".into());
    let mut tunnel = NetworkRequest::new(
        6,
        PHONE,
        "CONNECT",
        "https://pinned.example.com:443",
        "pinned.example.com",
        started(6),
    );
    tunnel.kind = NetworkKind::Tunnel;
    tunnel.state = NetworkState::Failed("The device refused Tether's certificate.".into());
    vec![
        http(
            1,
            "GET",
            &format!("{api}/v1/items?page=1"),
            Some(200),
            Some("application/json"),
            1234,
            Some(120),
        ),
        http(
            2,
            "POST",
            &format!("{api}/v1/login"),
            Some(401),
            Some("application/json"),
            52,
            Some(80),
        ),
        http(
            3,
            "GET",
            "https://cdn.example.com/logo.png",
            Some(200),
            Some("image/png"),
            53_248,
            Some(300),
        ),
        http(
            4,
            "GET",
            &format!("{api}/v1/items?page=2"),
            Some(500),
            Some("text/html; charset=utf-8"),
            2048,
            Some(1500),
        ),
        http(5, "GET", &format!("{api}/v1/slow"), None, None, 0, None),
        tunnel,
        failed,
        http(
            8,
            "PUT",
            "https://API.example.com/v1/items/9",
            Some(404),
            Some("application/json"),
            10,
            Some(40),
        ),
        http_on(
            REAL_PHONE,
            9,
            "GET",
            "https://phone.example.com/x",
            Some(200),
            Some("text/plain"),
            5,
            Some(10),
        ),
    ]
}

struct Setup {
    h: Harness,
    network: Arc<FakeNetworkHost>,
}

fn setup_with(script: Vec<Option<ApprovalDecision>>, requests: Vec<NetworkRequest>) -> Setup {
    let network = Arc::new(FakeNetworkHost::default());
    for request in requests {
        network.add_request(request);
    }
    let host = network.clone();
    let h = Harness::with(script, move |tool_host| tool_host.network = Some(host));
    Setup { h, network }
}

fn setup() -> Setup {
    setup_with(vec![], traffic())
}

fn automatic(device: &str) -> NetworkCaptureStatus {
    let mut status = NetworkCaptureStatus::new(device);
    status.routing = NetworkRouting::Automatic;
    status
}

fn failure(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Failed(message)) => message,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn invalid(result: Result<ToolOutput, ToolFailure>) -> String {
    match result {
        Err(ToolFailure::Invalid(message)) => message,
        other => panic!("expected invalid arguments, got {other:?}"),
    }
}

/// The ids on the request lines of a `network_requests` result, in the order shown.
fn ids(text: &str) -> Vec<u64> {
    text.lines()
        .skip(1)
        .map(|line| {
            line.trim_start_matches('#')
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect()
}

// MARK: Catalog

#[tokio::test]
async fn the_tools_exist_only_with_a_network_host() {
    let names: Vec<&str> = Tool::ALL
        .iter()
        .filter(|t| t.is_network())
        .map(|t| t.name())
        .collect();
    assert_eq!(names, NETWORK_TOOLS);

    let plain = Harness::new(vec![]);
    for tool in Tool::ALL.into_iter().filter(|t| t.is_network()) {
        assert!(!plain.host.offers(tool), "{}", tool.name());
    }
    let listed = plain.session.offered_tools().await;
    assert!(listed.iter().all(|tool| !tool.is_network()));
    assert_eq!(
        failure(plain.call("network_status", json!({})).await),
        "Network capture is not available in this build of Tether."
    );

    let s = setup();
    for tool in Tool::ALL.into_iter().filter(|t| t.is_network()) {
        assert!(s.h.host.offers(tool), "{}", tool.name());
    }
    // A Lookin host is independent of a network host.
    assert!(!s.h.host.offers(Tool::LookinStatus));
}

#[test]
fn the_catalog_describes_each_tool() {
    for tool in Tool::ALL.into_iter().filter(|t| t.is_network()) {
        let schema = tool.input_schema();
        let properties = schema["properties"].as_object().unwrap();
        assert!(properties.contains_key("device"), "{}", tool.name());
        assert!(!tool.description().is_empty());
        assert!(tool.name().starts_with("network_"));
    }
    let requests = Tool::NetworkRequests.input_schema();
    for key in ["url_contains", "method", "status", "after_id", "limit"] {
        assert!(requests["properties"].get(key).is_some(), "{key}");
    }
    assert!(requests.get("required").is_none());
    let request = Tool::NetworkRequest.input_schema();
    assert_eq!(request["required"], json!(["id"]));
    assert_eq!(
        request["properties"]["body"]["enum"],
        json!(["none", "request", "response", "both"])
    );
    // Starting capture reads everything the apps send, so it asks, like the other tools that do.
    assert!(Tool::NetworkStart.needs_approval());
    for tool in Tool::ALL.into_iter().filter(|t| t.is_network()) {
        assert_eq!(tool.needs_approval(), tool == Tool::NetworkStart);
    }
    // Conditions change how the device's traffic behaves, so they take its turn, and setting
    // the same ones twice changes nothing more.
    let conditions = Tool::NetworkSetConditions.annotations();
    assert!(!conditions.read_only);
    assert_eq!(conditions.destructive, Some(false));
    assert_eq!(conditions.idempotent, Some(true));
    assert!(Tool::NetworkSetConditions.is_serialized());
    let schema = Tool::NetworkSetConditions.input_schema();
    assert_eq!(
        schema["properties"]["preset"]["enum"],
        json!(["off", "wifi", "lte", "3g", "edge", "very-bad", "offline"])
    );
    for key in [
        "latency_ms",
        "download_kbps",
        "upload_kbps",
        "failure_percent",
        "offline",
        "hosts",
    ] {
        assert!(schema["properties"].get(key).is_some(), "{key}");
    }
    // Android emulators are routed automatically, and the tools say so.
    for tool in [
        Tool::NetworkStart,
        Tool::NetworkStop,
        Tool::NetworkStatus,
        Tool::NetworkSetConditions,
    ] {
        assert!(
            tool.description().contains("Android emulator"),
            "{}",
            tool.name()
        );
    }
    assert!(Tool::NetworkStart.description().contains("system store"));
    // The description says what is and is not affected.
    let description = Tool::NetworkSetConditions.description();
    for words in [
        "Only traffic through Tether's proxy",
        "system proxy",
        "fallback route",
        "Conditions end when capture stops",
    ] {
        assert!(description.contains(words), "{words}");
    }
    // Reads are read-only; start and stop take the device's turn like launch_app does.
    for tool in [
        Tool::NetworkStatus,
        Tool::NetworkRequests,
        Tool::NetworkRequest,
    ] {
        let annotations = tool.annotations();
        assert!(annotations.read_only && annotations.destructive.is_none());
        assert!(!tool.is_serialized());
    }
    assert!(Tool::NetworkStart.is_serialized() && Tool::NetworkStop.is_serialized());
    assert!(!Tool::NetworkClear.is_serialized() && !Tool::NetworkExportHar.is_serialized());
    assert_eq!(Tool::NetworkClear.annotations().destructive, Some(true));
    assert!(!Tool::NetworkExportHar.annotations().read_only);
    // The descriptions that show captured traffic warn about credentials.
    for tool in [Tool::NetworkStart, Tool::NetworkRequest] {
        assert!(
            tool.description().contains("credentials"),
            "{}",
            tool.name()
        );
        assert!(
            tool.description().contains("Authorization"),
            "{}",
            tool.name()
        );
    }
}

// MARK: Start, stop, status

#[tokio::test]
async fn starting_asks_the_user_first() {
    let s = setup_with(
        vec![
            Some(ApprovalDecision::Deny),
            Some(ApprovalDecision::AllowOnce),
            Some(ApprovalDecision::AllowForSession),
        ],
        vec![],
    );
    s.network.set_status(automatic(PHONE));
    let denied = s.h.call("network_start", json!({})).await;
    assert_eq!(
        denied,
        Err(ToolFailure::Denied(
            "The user declined to record the network traffic of Fake iPhone.".into()
        ))
    );
    assert!(s.network.calls().is_empty());
    assert_eq!(s.h.feed.finished()[0].outcome, ActivityOutcome::Denied);

    let text = s.h.text("network_start", json!({})).await;
    assert_eq!(s.network.calls()[0], "start FAKE-IPHONE");
    assert_eq!(
        text.lines().next().unwrap(),
        "Started network capture on Fake iPhone."
    );
    let titles = s.h.approvals.asked_titles();
    assert_eq!(titles, ["Record the network traffic of Fake iPhone?"; 2]);
    let detail = s.h.approvals.asked.lock().unwrap()[0]
        .detail
        .clone()
        .unwrap();
    assert!(
        detail.contains("Test Agent") && detail.contains("passwords"),
        "{detail}"
    );

    // "Allow for this session" is remembered; reading and stopping never ask.
    s.h.text("network_start", json!({})).await;
    s.h.text("network_start", json!({})).await;
    s.h.text("network_status", json!({})).await;
    s.h.text("network_stop", json!({})).await;
    assert_eq!(s.h.approvals.asked_titles().len(), 3);
}

#[tokio::test]
async fn start_on_a_simulator_explains_relaunching() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], vec![]);
    s.network.set_status(automatic(PHONE));
    let text = s.h.text("network_start", json!({})).await;
    assert_eq!(
        text,
        "Started network capture on Fake iPhone.\n\
         Network capture on Fake iPhone is on: proxy 127.0.0.1:9091. No requests recorded yet.\n\
         Tether sends this simulator's traffic through the proxy and trusts its certificate itself, so there is nothing to set up on the device.\n\
         The simulator's system proxy also captures Safari and web views. If the runtime blocks that setting, only newly launched apps using URLSession are captured. Relaunch an app if its traffic is missing (launch_app with terminate_running)."
    );
}

#[tokio::test]
async fn start_on_a_phone_lists_what_a_person_must_do() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], vec![]);
    let text =
        s.h.text("network_start", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(
        text,
        "Started network capture on Fake Phone.\n\
         Network capture on Fake Phone is on: proxy 192.168.1.20:9090. No requests recorded yet.\n\
         This phone has to be set up by hand, and you cannot do that yourself: ask the person with the device (request_user) to do the steps marked not done, then check again with network_status.\n\
         1. [not done] Set the Wi-Fi HTTP proxy to 192.168.1.20:9090 (Settings > Wi-Fi > the network's (i) button > Configure Proxy > Manual).\n\
         2. [not done] Open http://192.168.1.20:9090/ in Safari on the device and install the profile it downloads (Settings > General > VPN & Device Management).\n\
         3. [not done] Turn on full trust for the Tether certificate under Settings > General > About > Certificate Trust Settings."
    );
    assert_eq!(s.network.calls()[0], "start FAKE-PHONE");
}

#[tokio::test]
async fn stop_keeps_what_was_recorded() {
    let s = setup();
    s.network.set_status(automatic(PHONE));
    let text = s.h.text("network_stop", json!({})).await;
    assert_eq!(
        text,
        "Stopped network capture on Fake iPhone. The 8 recorded requests are kept until network_clear. The simulator is off Tether's proxy."
    );
    assert!(s.network.calls().contains(&"stop FAKE-IPHONE".to_owned()));
    // Nothing was cleared.
    assert_eq!(
        s.h.text("network_requests", json!({}))
            .await
            .lines()
            .count(),
        9
    );

    // A phone has no automatic route to take it off.
    let text =
        s.h.text("network_stop", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(
        text,
        "Stopped network capture on Fake Phone. The 1 recorded request is kept until network_clear."
    );
    let empty = setup_with(vec![], vec![]);
    assert_eq!(
        empty.h.text("network_stop", json!({})).await,
        "Stopped network capture on Fake iPhone. Nothing was recorded."
    );
}

#[tokio::test]
async fn status_in_each_state() {
    let s = setup();
    // Off, with something recorded.
    assert_eq!(
        s.h.text("network_status", json!({})).await,
        "Network capture on Fake iPhone is off. 8 requests are recorded, kept until network_clear. Call network_start to begin."
    );
    // Automatic and on.
    let mut status = automatic(PHONE);
    status.is_capturing = true;
    status.proxy_host = Some("127.0.0.1".into());
    status.proxy_port = Some(9100);
    s.network.set_status(status);
    let text = s.h.text("network_status", json!({})).await;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "Network capture on Fake iPhone is on: proxy 127.0.0.1:9100. 8 requests recorded."
    );
    assert!(lines[2].contains("captures Safari and web views"));
    assert!(lines[2].contains("newly launched apps using URLSession"));
    assert_eq!(lines.len(), 3);

    // Manual, step by step.
    let mut phone = NetworkCaptureStatus::new(REAL_PHONE);
    phone.is_capturing = true;
    phone.proxy_host = Some("10.0.0.5".into());
    phone.proxy_port = Some(8888);
    phone.certificate_download_url = Some("http://10.0.0.5:8888/".into());
    let steps = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.starts_with(['1', '2', '3']))
            .map(|l| l.chars().take_while(|c| *c != ']').collect::<String>())
            .collect()
    };
    s.network.set_status(phone.clone());
    let text =
        s.h.text("network_status", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(
        steps(&text),
        ["1. [not done", "2. [not done", "3. [not done"]
    );
    assert!(text.contains("Set the Wi-Fi HTTP proxy to 10.0.0.5:8888"));
    assert!(text.contains("Open http://10.0.0.5:8888/ in Safari"));
    assert!(text.contains("ask the person with the device (request_user)"));

    phone.has_seen_traffic = true;
    phone.has_downloaded_certificate = true;
    s.network.set_status(phone.clone());
    let text =
        s.h.text("network_status", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(steps(&text), ["1. [done", "2. [done", "3. [not done"]);

    phone.certificate_trust = CertificateTrust::Rejected;
    s.network.set_status(phone.clone());
    let text =
        s.h.text("network_status", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(steps(&text), ["1. [done", "2. [done", "3. [not done"]);
    assert!(text.contains(
        "The device is refusing the certificate, so this step is missing or the app pins its own certificate."
    ));

    phone.certificate_trust = CertificateTrust::Trusted;
    s.network.set_status(phone);
    let text =
        s.h.text("network_status", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(steps(&text), ["1. [done", "2. [done", "3. [done"]);
    assert!(text.contains("all three steps are done"));
    assert!(!text.contains("refusing"));
}

// MARK: Listing

#[tokio::test]
async fn the_list_shows_one_line_per_request_oldest_first() {
    let s = setup();
    let text = s.h.text("network_requests", json!({})).await;
    assert_eq!(
        text,
        "Showing 8 of 8 requests recorded on Fake iPhone.\n\
         #1 | GET | 200 | https://api.example.com/v1/items?page=1 | application/json | 1.2 KB | 120 ms\n\
         #2 | POST | 401 | https://api.example.com/v1/login | application/json | 52 B | 80 ms\n\
         #3 | GET | 200 | https://cdn.example.com/logo.png | image/png | 52.0 KB | 300 ms\n\
         #4 | GET | 500 | https://api.example.com/v1/items?page=2 | text/html | 2.0 KB | 1.5 s\n\
         #5 | GET | pending | https://api.example.com/v1/slow | - | - | -\n\
         #6 | tunnel | pinned.example.com | not read: The device refused Tether's certificate.\n\
         #7 | GET | failed: The server closed the connection. | https://api.example.com/v1/broken | - | - | 2.0 s\n\
         #8 | PUT | 404 | https://API.example.com/v1/items/9 | application/json | 10 B | 40 ms"
    );
    // The phone's own traffic is separate.
    let phone =
        s.h.text("network_requests", json!({"device": REAL_PHONE}))
            .await;
    assert_eq!(
        phone,
        "Showing 1 of 1 requests recorded on Fake Phone.\n\
         #9 | GET | 200 | https://phone.example.com/x | text/plain | 5 B | 10 ms"
    );
}

#[tokio::test]
async fn each_filter_alone() {
    let s = setup();
    let list = |arguments: serde_json::Value| {
        let s = &s;
        async move { s.h.text("network_requests", arguments).await }
    };
    assert_eq!(
        ids(&list(json!({"url_contains": "ITEMS"})).await),
        [1, 4, 8]
    );
    assert_eq!(
        ids(&list(json!({"url_contains": "no-such-text"})).await),
        Vec::<u64>::new()
    );
    assert_eq!(ids(&list(json!({"method": "get"})).await), [1, 3, 4, 5, 7]);
    assert_eq!(ids(&list(json!({"method": "POST"})).await), [2]);
    assert_eq!(ids(&list(json!({"status": "404"})).await), [8]);
    assert_eq!(ids(&list(json!({"status": 200})).await), [1, 3]);
    assert_eq!(ids(&list(json!({"status": "4xx"})).await), [2, 8]);
    assert_eq!(ids(&list(json!({"status": "5XX"})).await), [4]);
    assert_eq!(ids(&list(json!({"status": "2xx"})).await), [1, 3]);
    assert_eq!(
        ids(&list(json!({"status": "error"})).await),
        [2, 4, 6, 7, 8]
    );
    assert_eq!(ids(&list(json!({"after_id": 4})).await), [5, 6, 7, 8]);
    assert_eq!(ids(&list(json!({"after_id": 8})).await), Vec::<u64>::new());
    assert_eq!(ids(&list(json!({"limit": 3})).await), [6, 7, 8]);
}

#[tokio::test]
async fn filters_combine_and_the_limit_keeps_the_newest() {
    let s = setup();
    let list = |arguments: serde_json::Value| {
        let s = &s;
        async move { s.h.text("network_requests", arguments).await }
    };
    let text = list(json!({"method": "GET", "status": "error", "url_contains": "api"})).await;
    assert_eq!(ids(&text), [4, 7]);
    assert_eq!(
        text.lines().next().unwrap(),
        "Showing 2 of 2 matching requests (8 recorded on Fake iPhone)."
    );
    let text = list(json!({"status": "error", "limit": 2})).await;
    assert_eq!(ids(&text), [7, 8]);
    assert_eq!(
        text.lines().next().unwrap(),
        "Showing the newest 2 of 5 matching requests (8 recorded on Fake iPhone)."
    );
    let text = list(json!({"after_id": 2, "method": "GET", "limit": 2})).await;
    assert_eq!(ids(&text), [5, 7]);
    let text = list(json!({"limit": 1})).await;
    assert_eq!(
        text.lines().next().unwrap(),
        "Showing the newest 1 of 8 requests recorded on Fake iPhone."
    );
    // What happened since the last look: ask again with the last id seen.
    s.network.add_request(http(
        10,
        "GET",
        "https://api.example.com/v1/new",
        Some(200),
        None,
        0,
        Some(5),
    ));
    let text = list(json!({"after_id": 8})).await;
    assert_eq!(ids(&text), [10]);
    assert!(
        text.lines()
            .nth(1)
            .unwrap()
            .starts_with("#10 | GET | 200 | https://api.example.com/v1/new | - | 0 B | 5 ms")
    );
}

#[tokio::test]
async fn an_empty_list_says_why() {
    let s = setup();
    assert_eq!(
        s.h.text("network_requests", json!({"method": "DELETE"}))
            .await,
        "No requests match (8 requests recorded on Fake iPhone)."
    );
    let empty = setup_with(vec![], vec![]);
    assert_eq!(
        empty.h.text("network_requests", json!({})).await,
        "No requests are recorded on Fake iPhone. Capture is off; call network_start."
    );
    let mut status = automatic(PHONE);
    status.is_capturing = true;
    empty.network.set_status(status);
    assert_eq!(
        empty.h.text("network_requests", json!({})).await,
        "No requests are recorded on Fake iPhone. Capture is on but nothing has come through yet; network_status says what is still needed."
    );
}

#[tokio::test]
async fn bad_filters_are_rejected_before_the_host_is_asked() {
    let s = setup();
    for bad in ["6xx", "ok", "99", "4x"] {
        assert_eq!(
            invalid(s.h.call("network_requests", json!({"status": bad})).await),
            "network_requests: \"status\" must be a status code such as \"404\", a class such as \"4xx\", or \"error\"."
        );
    }
    assert_eq!(
        invalid(s.h.call("network_requests", json!({"limit": 201})).await),
        "network_requests: \"limit\" must be a whole number from 1 to 200."
    );
    assert_eq!(
        invalid(s.h.call("network_requests", json!({"after_id": "x"})).await),
        "network_requests: \"after_id\" must be a number."
    );
    assert!(s.network.calls().is_empty());
}

// MARK: One request

fn detailed() -> Setup {
    let s = setup();
    s.network.set_body(
        1,
        NetworkBodyPart::Response,
        NetworkBody::new(
            &br#"{"items":[]}"#[..],
            Some("application/json; charset=utf-8"),
        ),
    );
    s
}

#[tokio::test]
async fn a_request_shows_timings_headers_and_bodies_as_recorded() {
    let mut request = traffic().remove(0);
    request.http_version = Some("HTTP/2".into());
    request.request_headers = vec![
        NetworkHeader::new("accept", "application/json"),
        NetworkHeader::new("authorization", "Bearer secret-token"),
    ];
    request.response_headers = vec![NetworkHeader::new(
        "content-type",
        "application/json; charset=utf-8",
    )];
    request.responded_at = Some(started(1) + Duration::from_millis(85));
    let s = setup_with(vec![], vec![request]);
    s.network.set_body(
        1,
        NetworkBodyPart::Response,
        NetworkBody::new(
            &br#"{"items":[]}"#[..],
            Some("application/json; charset=utf-8"),
        ),
    );
    let text = s.h.text("network_request", json!({"id": "#1"})).await;
    // Nothing is redacted: the Authorization header is shown as the app sent it.
    assert_eq!(
        text,
        "#1 GET https://api.example.com/v1/items?page=1\n\
         Device: Fake iPhone\n\
         State: completed\n\
         Status: 200\n\
         HTTP version: HTTP/2\n\
         Started: 2023-11-14T22:13:21.000Z\n\
         Time to response headers: 85 ms\n\
         Total time: 120 ms\n\
         \n\
         Request headers (2):\n  accept: application/json\n  authorization: Bearer secret-token\n\
         \n\
         Response headers (1):\n  content-type: application/json; charset=utf-8\n\
         \n\
         Request body: none.\n\
         \n\
         Response body (12 B, application/json):\n{\"items\":[]}"
    );
}

#[tokio::test]
async fn body_choices_and_the_curl_command() {
    let s = detailed();
    s.network.set_body(
        1,
        NetworkBodyPart::Request,
        NetworkBody::new(&b"q=1"[..], Some("application/x-www-form-urlencoded")),
    );
    let both = s.h.text("network_request", json!({"id": 1})).await;
    assert!(
        both.contains("Request body (3 B, application/x-www-form-urlencoded):\nq=1"),
        "{both}"
    );
    assert!(
        both.contains("Response body (12 B, application/json):"),
        "{both}"
    );
    assert!(!both.contains("cURL"));

    let calls_before = s.network.calls().len();
    let none =
        s.h.text("network_request", json!({"id": 1, "body": "none"}))
            .await;
    assert!(!none.contains("body"), "{none}");
    assert!(
        !s.network.calls()[calls_before..]
            .iter()
            .any(|c| c.starts_with("body "))
    );

    let request_only =
        s.h.text("network_request", json!({"id": 1, "body": "request"}))
            .await;
    assert!(request_only.contains("Request body (3 B") && !request_only.contains("Response body"));
    let response_only =
        s.h.text("network_request", json!({"id": 1, "body": "response"}))
            .await;
    assert!(
        response_only.contains("Response body (12 B") && !response_only.contains("Request body")
    );

    let curl =
        s.h.text(
            "network_request",
            json!({"id": 1, "body": "none", "curl": true}),
        )
        .await;
    assert!(
        curl.ends_with("\n\ncURL:\ncurl -X GET 'https://api.example.com/v1/items?page=1'"),
        "{curl}"
    );
}

#[tokio::test]
async fn text_binary_cut_and_missing_bodies() {
    let s = setup();
    s.network.set_body(
        3,
        NetworkBodyPart::Response,
        NetworkBody::new(&[0x89u8, 0x50, 0x4E, 0x47, 0, 1, 2][..], Some("image/png")),
    );
    let png = s.h.text("network_request", json!({"id": 3})).await;
    assert!(png.contains("Request body: none."), "{png}");
    assert!(
        png.contains("Response body: binary, 7 B, image/png; not shown."),
        "{png}"
    );

    // UTF-8 under an unknown type is text; the cut does not split a character.
    s.network.set_body(
        4,
        NetworkBodyPart::Response,
        NetworkBody::new("héllo wörld".as_bytes(), None),
    );
    let cut =
        s.h.text(
            "network_request",
            json!({"id": 4, "body": "response", "max_body_bytes": 2}),
        )
        .await;
    assert!(
        cut.ends_with(
            "Response body (13 B, text/html):\nh\n[Showing the first 2 of 13 bytes; pass a larger max_body_bytes to see more.]"
        ),
        "{cut}"
    );
    let whole =
        s.h.text("network_request", json!({"id": 4, "body": "response"}))
            .await;
    assert!(
        whole.ends_with("Response body (13 B, text/html):\nhéllo wörld"),
        "{whole}"
    );

    // The capture itself kept only the beginning.
    let mut big = NetworkBody::new("x".repeat(100).into_bytes(), Some("text/plain"));
    big.is_truncated = true;
    s.network.set_body(2, NetworkBodyPart::Request, big);
    let truncated =
        s.h.text("network_request", json!({"id": 2, "body": "request"}))
            .await;
    assert!(
        truncated.ends_with(
            "[Tether's capture kept only the first 100 B of this body, which was larger than its capture limit; the rest is not recorded.]"
        ),
        "{truncated}"
    );

    // Bodies a pending request has not got yet.
    let pending = s.h.text("network_request", json!({"id": 5})).await;
    assert!(
        pending.contains("State: pending (no response yet)"),
        "{pending}"
    );
    assert!(
        pending.contains("Response body: none yet; the request is still pending."),
        "{pending}"
    );

    // Empty, and too large for one call.
    s.network.set_body(
        8,
        NetworkBodyPart::Response,
        NetworkBody::new(&b""[..], None),
    );
    let empty =
        s.h.text("network_request", json!({"id": 8, "body": "response"}))
            .await;
    assert!(empty.ends_with("Response body: empty."), "{empty}");
    s.network.set_body(
        1,
        NetworkBodyPart::Response,
        NetworkBody::new(vec![b'a'; 300_000], Some("text/plain")),
    );
    let large =
        s.h.text(
            "network_request",
            json!({"id": 1, "body": "response", "max_body_bytes": 262_144}),
        )
        .await;
    assert!(
        large.contains(
            "[Showing the first 262144 of 300000 bytes; max_body_bytes allows at most 262144.]"
        ),
        "{large}"
    );
    assert_eq!(
        invalid(
            s.h.call(
                "network_request",
                json!({"id": 1, "max_body_bytes": 262_145})
            )
            .await
        ),
        "network_request: \"max_body_bytes\" must be a whole number from 1 to 262144."
    );
}

#[tokio::test]
async fn failed_requests_and_tunnels_say_what_happened() {
    let s = setup();
    let failed = s.h.text("network_request", json!({"id": 7})).await;
    assert!(
        failed.contains("State: failed: The server closed the connection."),
        "{failed}"
    );
    assert!(!failed.contains("Status:"), "{failed}");
    assert!(failed.contains("Request headers: none") && failed.contains("Response headers: none"));
    assert!(failed.contains("Total time: 2.0 s"));

    let calls_before = s.network.calls().len();
    let tunnel = s.h.text("network_request", json!({"id": 6})).await;
    assert!(
        tunnel.starts_with("#6 CONNECT https://pinned.example.com:443 (an encrypted tunnel)\n"),
        "{tunnel}"
    );
    assert!(
        tunnel.contains("the device refused Tether's certificate"),
        "{tunnel}"
    );
    assert!(
        !tunnel.contains("Request headers") && !tunnel.contains("body"),
        "{tunnel}"
    );
    // A tunnel has no bodies to ask the host for.
    assert!(
        !s.network.calls()[calls_before..]
            .iter()
            .any(|c| c.starts_with("body "))
    );
}

#[tokio::test]
async fn a_request_belongs_to_the_device_it_was_recorded_on() {
    let s = setup();
    // #9 is the phone's; asking for it on the simulator finds nothing and reads no body.
    assert_eq!(
        failure(s.h.call("network_request", json!({"id": 9})).await),
        "There is no request #9 recorded on Fake iPhone. network_requests lists the ids that are."
    );
    assert!(
        !s.network
            .calls()
            .iter()
            .any(|c| c.starts_with("body ") || c.starts_with("curl "))
    );
    let phone =
        s.h.text("network_request", json!({"id": 9, "device": REAL_PHONE}))
            .await;
    assert!(
        phone.starts_with("#9 GET https://phone.example.com/x\nDevice: Fake Phone\n"),
        "{phone}"
    );
    assert_eq!(
        failure(s.h.call("network_request", json!({"id": 99})).await),
        "There is no request #99 recorded on Fake iPhone. network_requests lists the ids that are."
    );
    assert_eq!(
        invalid(s.h.call("network_request", json!({})).await),
        "network_request: \"id\" is required."
    );
    assert_eq!(
        invalid(s.h.call("network_request", json!({"id": "abc"})).await),
        "network_request: \"id\" must be a request id from network_requests, such as \"#12\"."
    );
}

// MARK: Clear and export

#[tokio::test]
async fn clear_forgets_one_devices_requests() {
    let s = setup();
    assert_eq!(
        s.h.text("network_clear", json!({})).await,
        "Cleared the 8 requests recorded on Fake iPhone."
    );
    assert_eq!(
        s.h.text("network_requests", json!({})).await,
        "No requests are recorded on Fake iPhone. Capture is off; call network_start."
    );
    // The other device keeps its own.
    assert!(
        s.h.text("network_requests", json!({"device": REAL_PHONE}))
            .await
            .contains("#9 ")
    );
    assert_eq!(
        s.h.text("network_clear", json!({})).await,
        "Nothing was recorded on Fake iPhone, so nothing was cleared."
    );
}

#[tokio::test]
async fn export_writes_a_har_named_after_the_device_and_time() {
    let s = setup();
    let downloads = s.h.host.paths.downloads.clone();
    let text = s.h.text("network_export_har", json!({})).await;
    let files: Vec<_> = std::fs::read_dir(&downloads)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let name = files[0].file_name().unwrap().to_str().unwrap().to_owned();
    assert!(
        name.starts_with("Fake iPhone network 20") && name.ends_with(".har"),
        "{name}"
    );
    assert_eq!(
        text,
        format!(
            "Saved 8 requests of Fake iPhone as a HAR 1.2 file to {}. It holds everything as recorded, credentials included.",
            files[0].display()
        )
    );
    let har: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&files[0]).unwrap()).unwrap();
    assert_eq!(har["log"]["version"], "1.2");
    assert_eq!(har["log"]["entries"].as_array().unwrap().len(), 8);
    assert_eq!(s.network.exports(), [(PHONE.to_owned(), None)]);

    // A second export never replaces the first, even within the same second.
    s.h.text("network_export_har", json!({})).await;
    assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 2);

    // Into a folder the agent names (created when missing), under the same kind of name.
    let folder = s.h.home.join("captures/today");
    let text =
        s.h.text(
            "network_export_har",
            json!({"path": folder.to_str().unwrap()}),
        )
        .await;
    assert!(text.contains(folder.to_str().unwrap()), "{text}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    // To a file: written as named, replacing one that is there, like save_screenshot.
    let file = s.h.home.join("out/mine.har");
    for _ in 0..2 {
        let text =
            s.h.text(
                "network_export_har",
                json!({"path": file.to_str().unwrap()}),
            )
            .await;
        assert!(text.contains(file.to_str().unwrap()), "{text}");
    }
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("\"version\":\"1.2\"")
    );
    assert_eq!(
        std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
        1
    );
    let phone =
        s.h.text(
            "network_export_har",
            json!({"path": "~/phone.har", "device": REAL_PHONE}),
        )
        .await;
    assert!(
        phone.starts_with("Saved 1 request of Fake Phone as a HAR 1.2 file to "),
        "{phone}"
    );
    assert!(s.h.home.join("phone.har").exists());

    assert_eq!(
        invalid(
            s.h.call("network_export_har", json!({"path": "relative.har"}))
                .await
        ),
        "network_export_har: \"path\" must be an absolute path on this Mac."
    );
    assert_eq!(
        invalid(
            s.h.call("network_export_har", json!({"path": "/tmp/x.json"}))
                .await
        ),
        "network_export_har: \"path\" must end in .har, or be a folder."
    );
}

#[tokio::test]
async fn a_failed_export_leaves_the_file_that_was_there() {
    let s = setup();
    let folder = s.h.home.join("out");
    let file = folder.join("mine.har");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&file, "an earlier export").unwrap();
    s.network.set_full_disk(true);
    assert_eq!(
        failure(
            s.h.call(
                "network_export_har",
                json!({"path": file.to_str().unwrap()})
            )
            .await
        ),
        format!(
            "Could not write {}: No space left on device.",
            file.display()
        )
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "an earlier export");
    let text = failure(
        s.h.call(
            "network_export_har",
            json!({"path": folder.to_str().unwrap()}),
        )
        .await,
    );
    assert!(
        text.starts_with(&format!(
            "Could not write {}/Fake iPhone network 20",
            folder.display()
        )) && text.ends_with(".har: No space left on device."),
        "{text}"
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
}

#[tokio::test]
async fn exports_at_the_same_time_each_get_their_file() {
    let s = setup();
    let folder = s.h.home.join("both");
    let export = || {
        s.h.text(
            "network_export_har",
            json!({"path": folder.to_str().unwrap()}),
        )
    };
    let (one, two) = tokio::join!(export(), export());
    assert_ne!(one, two);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
}

// MARK: Errors, devices, cancellation

#[tokio::test]
async fn host_errors_reach_the_agent() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowForSession)], traffic());
    s.network.fail(Some(NetworkError::Unsupported(
        "No proxy port is free on this Mac.".into(),
    )));
    for (tool, arguments) in [
        ("network_start", json!({})),
        ("network_stop", json!({})),
        ("network_status", json!({})),
        ("network_requests", json!({})),
        ("network_request", json!({"id": 1})),
        ("network_clear", json!({})),
        ("network_export_har", json!({})),
    ] {
        assert_eq!(
            failure(s.h.call(tool, arguments).await),
            "No proxy port is free on this Mac.",
            "{tool}"
        );
    }
    // Nothing was written for the failed export.
    assert!(!s.h.host.paths.downloads.exists());

    // Only the failing part fails: a body the host cannot read stops `network_request`.
    s.network
        .fail(Some(NetworkError::NotFound("The request is gone.".into())));
    assert_eq!(
        failure(s.h.call("network_requests", json!({})).await),
        "The request is gone."
    );
    s.network.fail(Some(NetworkError::Cancelled));
    assert_eq!(
        s.h.call("network_status", json!({})).await,
        Err(ToolFailure::Cancelled)
    );
}

fn add_android(s: &Setup, id: &str, name: &str, kind: DeviceKind) {
    let mut android = sample_devices(s.h.backend.id())[0].clone();
    android.id = id.into();
    android.name = name.into();
    android.kind = kind;
    android.platform = DevicePlatform::Android;
    let mut devices = sample_devices(s.h.backend.id());
    devices.push(android);
    s.h.backend.set_devices(devices);
}

#[tokio::test]
async fn android_phones_are_routed_automatically() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], vec![]);
    add_android(&s, "PHONE-1", "Pixel", DeviceKind::Physical);
    let mut status = automatic("PHONE-1");
    status.proxy_host = Some("127.0.0.1".into());
    status.proxy_port = Some(9300);
    s.network.set_status(status);

    let text =
        s.h.text("network_start", json!({"device": "PHONE-1"}))
            .await;
    assert!(
        text.contains("Network capture on Pixel is on: proxy 127.0.0.1:9300."),
        "{text}"
    );
    assert!(text.contains("adb reverse"), "{text}");
}

#[tokio::test]
async fn android_emulators_are_routed_automatically() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], vec![]);
    add_android(&s, "EMU-1", "Pixel", DeviceKind::Emulator);
    let mut status = automatic("EMU-1");
    status.proxy_host = Some("10.0.2.2".into());
    status.proxy_port = Some(9300);
    s.network.set_status(status);

    let text = s.h.text("network_start", json!({"device": "EMU-1"})).await;
    assert!(
        text.contains("Network capture on Pixel is on: proxy 10.0.2.2:9300."),
        "{text}"
    );
    assert!(
        text.contains("Android's global HTTP proxy setting"),
        "{text}"
    );
    assert!(text.contains("apps already running included"), "{text}");
    assert!(text.contains("system certificates"), "{text}");
    assert!(!text.contains("relaunched"), "{text}");
    assert!(!text.contains("request_user"), "{text}");

    let text =
        s.h.text(
            "network_set_conditions",
            json!({"device": "EMU-1", "preset": "3g"}),
        )
        .await;
    assert!(
        text.contains("Apps that follow Android's proxy setting are affected"),
        "{text}"
    );

    let text = s.h.text("network_stop", json!({"device": "EMU-1"})).await;
    assert!(
        text.ends_with("Android's proxy setting is off again, so apps connect directly."),
        "{text}"
    );
    assert_eq!(
        s.network
            .calls()
            .iter()
            .filter(|c| c.starts_with("stop"))
            .count(),
        1
    );
}

#[tokio::test]
async fn an_emulator_that_cannot_trust_the_certificate_asks_for_the_person() {
    let s = setup();
    add_android(&s, "EMU-1", "Pixel", DeviceKind::Emulator);
    let mut status = automatic("EMU-1");
    status.is_capturing = true;
    status.proxy_host = Some("10.0.2.2".into());
    status.proxy_port = Some(9300);
    status.certificate_step = Some("Install Tether-CA.crt from Downloads.".into());
    s.network.set_status(status.clone());
    let text = s.h.text("network_status", json!({"device": "EMU-1"})).await;
    assert!(
        text.contains("ask the person with the emulator (request_user)"),
        "{text}"
    );
    assert!(
        text.ends_with("1. [not done] Install Tether-CA.crt from Downloads."),
        "{text}"
    );

    status.certificate_trust = CertificateTrust::Trusted;
    s.network.set_status(status);
    let text = s.h.text("network_status", json!({"device": "EMU-1"})).await;
    assert!(text.contains("HTTPS is being read"), "{text}");
    assert!(
        text.ends_with("1. [done] Install Tether-CA.crt from Downloads."),
        "{text}"
    );
}

#[tokio::test]
async fn unknown_devices_and_ambiguity_are_the_pipelines_errors() {
    let s = setup();
    assert_eq!(
        failure(s.h.call("network_status", json!({"device": "Nokia"})).await),
        "No device matches \"Nokia\"."
    );
    assert!(s.network.calls().is_empty());
}

#[tokio::test]
async fn activity_lines_name_the_tool() {
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], traffic());
    s.h.text("network_start", json!({})).await;
    s.h.text("network_request", json!({"id": "#2"})).await;
    s.h.text("network_requests", json!({})).await;
    let summaries: Vec<String> =
        s.h.feed
            .finished()
            .iter()
            .map(|a| a.summary.clone())
            .collect();
    assert_eq!(
        summaries,
        [
            "Start network capture on Fake iPhone",
            "Read network request #2",
            "List network requests"
        ]
    );
}

/// Answers nothing, ever.
struct Silent;

#[async_trait]
impl NetworkHost for Silent {
    async fn status(&self, _: &str) -> NetworkResult<NetworkCaptureStatus> {
        std::future::pending().await
    }
    async fn start_capture(&self, _: &str) -> NetworkResult<NetworkCaptureStatus> {
        std::future::pending().await
    }
    async fn stop_capture(&self, _: &str) -> NetworkResult<()> {
        std::future::pending().await
    }
    async fn requests(&self, _: &str) -> NetworkResult<Vec<NetworkRequest>> {
        std::future::pending().await
    }
    async fn body(&self, _: u64, _: NetworkBodyPart) -> NetworkResult<Option<NetworkBody>> {
        std::future::pending().await
    }
    async fn clear(&self, _: &str) -> NetworkResult<()> {
        std::future::pending().await
    }
    async fn export_har(
        &self,
        _: &str,
        _: Option<Vec<u64>>,
        file: &std::path::Path,
    ) -> NetworkResult<usize> {
        std::fs::write(file, "{").unwrap();
        std::future::pending().await
    }
    async fn curl_command(&self, _: u64) -> NetworkResult<String> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn calls_stop_when_cancelled() {
    let h = Harness::with(vec![], |t| t.network = Some(Arc::new(Silent)));
    for (tool, arguments) in [
        ("network_status", json!({})),
        ("network_requests", json!({})),
        ("network_clear", json!({})),
        ("network_export_har", json!({})),
    ] {
        let token = CancellationToken::new();
        let cancel = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            cancel.cancel();
        });
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            with_cancellation(token, h.call(tool, arguments)),
        )
        .await
        .expect("the call returns once cancelled");
        assert_eq!(result, Err(ToolFailure::Cancelled), "{tool}");
    }
    // The export had begun its file; nothing of it stays.
    assert!(!h.host.paths.downloads.exists());
}

#[tokio::test]
async fn batch_can_start_a_capture_and_relaunch() {
    // start_capture is a batch step like any tool: approval, then the step's text.
    let s = setup_with(vec![Some(ApprovalDecision::AllowOnce)], vec![]);
    s.network.set_status(automatic(PHONE));
    let text = s
        .h
        .text(
            "batch",
            json!({"steps": [
                {"tool": "network_start"},
                {"tool": "launch_app", "arguments": {"bundle_id": "com.example.Notes", "terminate_running": true}},
                {"tool": "network_status"}
            ]}),
        )
        .await;
    assert!(text.starts_with("Ran all 3 steps."), "{text}");
    assert!(
        text.contains("Step 1 (network_start): Started network capture on Fake iPhone."),
        "{text}"
    );
    assert!(
        text.contains("Step 3 (network_status): Network capture on Fake iPhone is on"),
        "{text}"
    );
    assert_eq!(
        s.h.approvals.asked_titles(),
        ["Record the network traffic of Fake iPhone?"]
    );
}

/// A host that selects where its records are, and counts what its answers bring to the tools.
#[derive(Default)]
struct InPlace {
    inner: FakeNetworkHost,
    whole_histories: AtomicUsize,
    brought: AtomicUsize,
}

#[async_trait]
impl NetworkHost for InPlace {
    async fn status(&self, device: &str) -> NetworkResult<NetworkCaptureStatus> {
        self.inner.status(device).await
    }
    async fn start_capture_reporting(
        &self,
        device: &str,
    ) -> NetworkResult<(NetworkCaptureStatus, bool)> {
        self.inner.start_capture_reporting(device).await
    }
    async fn stop_capture(&self, device: &str) -> NetworkResult<()> {
        self.inner.stop_capture(device).await
    }
    async fn requests(&self, device: &str) -> NetworkResult<Vec<NetworkRequest>> {
        self.whole_histories.fetch_add(1, Ordering::SeqCst);
        self.inner.requests(device).await
    }
    async fn select_requests(
        &self,
        device: &str,
        query: &RequestQuery,
    ) -> NetworkResult<RequestSelection<NetworkRequest>> {
        let selection = query.select_from_all(&self.inner.requests(device).await?);
        self.brought
            .fetch_add(selection.requests.len(), Ordering::SeqCst);
        Ok(selection)
    }
    async fn body(&self, id: u64, part: NetworkBodyPart) -> NetworkResult<Option<NetworkBody>> {
        self.inner.body(id, part).await
    }
    async fn clear(&self, device: &str) -> NetworkResult<()> {
        self.inner.clear(device).await
    }
    async fn export_har(
        &self,
        device: &str,
        ids: Option<Vec<u64>>,
        file: &std::path::Path,
    ) -> NetworkResult<usize> {
        self.inner.export_har(device, ids, file).await
    }
    async fn curl_command(&self, id: u64) -> NetworkResult<String> {
        self.inner.curl_command(id).await
    }
}

/// However long the history, a call brings only what its answer shows.
#[tokio::test]
async fn a_call_brings_only_the_requests_it_shows() {
    let network = Arc::new(InPlace::default());
    for id in 1..=2_000 {
        let url = format!("https://example.com/{id}");
        let status = if id % 2 == 0 { 200 } else { 404 };
        network
            .inner
            .add_request(http(id, "GET", &url, Some(status), None, 5, Some(10)));
    }
    let host = network.clone();
    let h = Harness::with(vec![Some(ApprovalDecision::AllowOnce)], move |t| {
        t.network = Some(host);
    });
    for (tool, arguments, brought, said) in [
        ("network_start", json!({}), 0, "2000 requests recorded."),
        ("network_status", json!({}), 0, "2000 requests recorded."),
        (
            "network_status",
            json!({"format": "json"}),
            0,
            "\"recorded\":2000",
        ),
        (
            "network_requests",
            json!({"limit": 1}),
            1,
            "Showing the newest 1 of 2000 requests recorded on Fake iPhone.\n#2000 |",
        ),
        (
            "network_requests",
            json!({"status": "4xx", "limit": 7}),
            7,
            "Showing the newest 7 of 1000 matching requests (2000 recorded on Fake iPhone).\n#1987 |",
        ),
        (
            "network_requests",
            json!({"status": "5xx", "format": "json"}),
            0,
            "\"matching\":0",
        ),
        (
            "network_requests",
            json!({"format": "json"}),
            50,
            "\"oldestId\":1,",
        ),
        ("network_request", json!({"id": 3}), 1, "#3 GET"),
        (
            "network_stop",
            json!({}),
            0,
            "The 2000 recorded requests are kept",
        ),
        ("network_clear", json!({}), 0, "Cleared the 2000 requests"),
    ] {
        network.brought.store(0, Ordering::SeqCst);
        let text = h.text(tool, arguments.clone()).await;
        assert!(text.contains(said), "{tool} {arguments}: {text}");
        let crossed = network.brought.load(Ordering::SeqCst);
        assert_eq!(crossed, brought, "{tool} {arguments}");
    }
    assert_eq!(network.whole_histories.load(Ordering::SeqCst), 0);
}

// MARK: Conditions

#[tokio::test]
async fn conditions_need_capture_first() {
    let s = setup();
    s.network.set_status(automatic(PHONE));
    let message = failure(
        s.h.call("network_set_conditions", json!({"preset": "3g"}))
            .await,
    );
    assert_eq!(
        message,
        "Network capture is off on Fake iPhone. Conditions apply to traffic through Tether's proxy, so call network_start first."
    );
    assert!(
        !s.network
            .calls()
            .iter()
            .any(|c| c.starts_with("conditions"))
    );
}

#[tokio::test]
async fn a_preset_is_applied_and_reported_by_status() {
    let s = setup();
    let mut status = automatic(PHONE);
    status.is_capturing = true;
    status.proxy_host = Some("127.0.0.1".into());
    status.proxy_port = Some(9091);
    s.network.set_status(status);
    let text =
        s.h.text("network_set_conditions", json!({"preset": "3g"}))
            .await;
    assert!(
        text.starts_with(
            "Applied network conditions on Fake iPhone: 3G: +100 ms latency, 780 kbit/s down, 330 kbit/s up.\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("only HTTP and HTTPS traffic through Tether's proxy"),
        "{text}"
    );
    assert!(text.contains("relaunch it"), "{text}");
    assert!(
        s.network
            .calls()
            .contains(&"conditions FAKE-IPHONE 3G".to_owned())
    );

    let status = s.h.text("network_status", json!({})).await;
    assert!(
        status.contains("Network conditions: 3G: +100 ms latency, 780 kbit/s down, 330 kbit/s up."),
        "{status}"
    );

    let text =
        s.h.text("network_set_conditions", json!({"preset": "off"}))
            .await;
    assert_eq!(
        text,
        "Lifted network conditions on Fake iPhone; its traffic runs at full speed."
    );
    assert!(
        s.network
            .calls()
            .contains(&"conditions FAKE-IPHONE off".to_owned())
    );
    let status = s.h.text("network_status", json!({})).await;
    assert!(!status.contains("Network conditions"), "{status}");
}

#[tokio::test]
async fn custom_values_and_hosts_adjust_or_replace_a_preset() {
    let s = setup();
    let mut status = automatic(PHONE);
    status.is_capturing = true;
    s.network.set_status(status);
    let text = s
        .h
        .text(
            "network_set_conditions",
            json!({"latency_ms": 250, "download_kbps": 1500, "failure_percent": 5, "hosts": ["*.example.com"]}),
        )
        .await;
    assert!(
        text.contains("Custom: +250 ms latency, 1500 kbit/s down, 5% of connections fail; only for *.example.com."),
        "{text}"
    );
    let text = s
        .h
        .text(
            "network_set_conditions",
            json!({"preset": "edge", "upload_kbps": 0, "hosts": "api.example.com, cdn.example.com"}),
        )
        .await;
    assert!(
        text.contains("Edge (adjusted): +400 ms latency, 240 kbit/s down; only for api.example.com, cdn.example.com."),
        "{text}"
    );
    let text =
        s.h.text("network_set_conditions", json!({"preset": "offline"}))
            .await;
    assert!(
        text.contains("Offline: offline (every new connection fails at once)"),
        "{text}"
    );
    // The fake keeps what it is given; the engine treats conditions that change nothing as
    // none, which the tool reports as full speed.
    let text =
        s.h.text("network_set_conditions", json!({"preset": "wifi"}))
            .await;
    assert!(text.contains("Wi-Fi: no changes"), "{text}");
}

#[tokio::test]
async fn bad_conditions_are_rejected_before_the_host_is_asked() {
    let s = setup();
    let mut status = automatic(PHONE);
    status.is_capturing = true;
    s.network.set_status(status);
    for (args, message) in [
        (
            json!({}),
            "network_set_conditions: give a preset (or \"off\"), or at least one of latency_ms, download_kbps, upload_kbps, failure_percent and offline.",
        ),
        (
            json!({"preset": "5g"}),
            "network_set_conditions: \"preset\" must be one of \"off\", \"wifi\", \"lte\", \"3g\", \"edge\", \"very-bad\", \"offline\".",
        ),
        (
            json!({"preset": "off", "latency_ms": 10}),
            "network_set_conditions: \"off\" lifts every condition, so give no other values with it.",
        ),
        (
            json!({"failure_percent": 101}),
            "network_set_conditions: \"failure_percent\" must be a whole number from 0 to 100.",
        ),
        (
            json!({"latency_ms": 60_001}),
            "network_set_conditions: \"latency_ms\" must be a whole number from 0 to 60000.",
        ),
        (
            json!({"latency_ms": 5, "hosts": [1]}),
            "network_set_conditions: \"hosts\" must be a list of host names such as \"example.com\" or \"*.example.com\".",
        ),
    ] {
        assert_eq!(
            invalid(s.h.call("network_set_conditions", args).await),
            message
        );
    }
    assert!(
        !s.network
            .calls()
            .iter()
            .any(|c| c.starts_with("conditions"))
    );
}

#[tokio::test]
async fn requests_slowed_by_conditions_are_marked() {
    let mut slowed = http(
        1,
        "GET",
        "https://api.example.com/v1/items",
        Some(200),
        Some("application/json"),
        10,
        Some(450),
    );
    slowed.conditions = Some("3G, +100 ms, 780 down / 330 up kbit/s".into());
    let s = setup_with(vec![], vec![slowed]);
    let list = s.h.text("network_requests", json!({})).await;
    assert!(
        list.lines()
            .nth(1)
            .unwrap()
            .ends_with("| 450 ms | conditions: 3G, +100 ms, 780 down / 330 up kbit/s"),
        "{list}"
    );
    let detail =
        s.h.text("network_request", json!({"id": 1, "body": "none"}))
            .await;
    assert!(
        detail.contains("Network conditions: 3G, +100 ms, 780 down / 330 up kbit/s (Tether slowed or failed this on purpose; the timings include it)"),
        "{detail}"
    );
}
