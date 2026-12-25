//! The MCP server over a real Unix socket: handshake, tools, cancellation on disconnect,
//! lifecycle, status and the state file.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use tether_core::device::RunningDevice;
use tether_core::host::{ActivityOutcome, ApprovalDecision, ServerStatus};
use tether_core::server::{AgentServer, CAPACITY_METHOD, RUNNING_METHOD, STOP_METHOD, SocketError};
use tether_core::statefile::{
    HostState, ServerState, ServerSwitch, host_state, read_state, write_state,
};
use tether_core::testing::FakeBackend;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

struct Client {
    lines: tokio::io::Lines<BufReader<OwnedReadHalf>>,
    write: OwnedWriteHalf,
    next_id: i64,
}

impl Client {
    async fn connect(path: &std::path::Path) -> Self {
        let stream = UnixStream::connect(path).await.unwrap();
        let (read, write) = stream.into_split();
        Self {
            lines: BufReader::new(read).lines(),
            write,
            next_id: 1,
        }
    }

    async fn send(&mut self, message: Value) {
        self.write
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Sends a request and returns its response, skipping notifications.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send_request(method, params).await;
        self.response(id).await
    }

    async fn send_request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        id
    }

    async fn response(&mut self, id: i64) -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
                .await
                .expect("a response in time")
                .unwrap()
                .expect("the connection stays open");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    async fn handshake(path: &std::path::Path) -> (Self, Value) {
        Self::handshake_as(path, "test-agent", json!({})).await
    }

    /// A handshake from an agent whose software is called `software` (`clientInfo.name`).
    async fn handshake_as(
        path: &std::path::Path,
        software: &str,
        capabilities: Value,
    ) -> (Self, Value) {
        let mut client = Self::connect(path).await;
        let response = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": capabilities,
                    "clientInfo": {"name": software, "title": "Test Agent", "version": "9.9"}
                }),
            )
            .await;
        client
            .send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        (client, response)
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }

    /// What every request of a client of the 2026-07-28 protocol carries in `_meta`. Such a
    /// client sends no `initialize`.
    fn inline_meta(software: &str, title: &str) -> Value {
        json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo":
                {"name": software, "title": title, "version": "9.9"},
            "io.modelcontextprotocol/clientCapabilities": {}
        })
    }
}

fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

struct Setup {
    server: AgentServer,
    approvals: Arc<ScriptedApprovals>,
    feed: Arc<Feed>,
    path: std::path::PathBuf,
}

fn setup(script: Vec<Option<ApprovalDecision>>) -> Setup {
    let approvals = ScriptedApprovals::new(script);
    let feed = Arc::new(Feed::default());
    let (host, _home) = host(
        approvals.clone(),
        feed.clone(),
        Arc::new(FakeBackend::new()),
    );
    let path = tether_scratch::socket_path("srv");
    let server = AgentServer::new(host, path.clone(), "1.2.3");
    Setup {
        server,
        approvals,
        feed,
        path,
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(folder) = self.path.parent() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// `tether status` reads the Mac's counts with a method that is no tool. A host that does not count
/// answers as one that never heard of it, and so does any other unknown method.
#[tokio::test(flavor = "multi_thread")]
async fn the_mac_s_capacity_is_a_method_and_not_a_tool() {
    let backend = Arc::new(FakeBackend::new());
    let feed = Arc::new(Feed::default());
    let (host, _home) = host(
        ScriptedApprovals::new(vec![]),
        feed.clone(),
        backend.clone(),
    );
    let path = tether_scratch::socket_path("cap");
    let server = AgentServer::new(host, path.clone(), "1.2.3");
    server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&path).await;

    let silent = client.request(CAPACITY_METHOD, json!({})).await;
    assert_eq!(silent["error"]["code"], -32601);
    let counts = json!({"ios": {"running": 2, "limit": 3}});
    *backend.capacity.lock().unwrap() = Some(counts.clone());
    let answer = client.request(CAPACITY_METHOD, json!({})).await;
    assert_eq!(answer["result"], counts);
    let unknown = client.request("tether/other", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);

    let tools = client.request("tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().all(|tool| tool["name"] != CAPACITY_METHOD));
    server.stop().await;
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// `tether shutdown --all` reads the list and stops one device after the other. A host that cannot
/// say who started its devices answers as one that never heard of the list.
#[tokio::test(flavor = "multi_thread")]
async fn running_devices_are_listed_and_stopped_by_the_start_that_was_listed() {
    let backend = Arc::new(FakeBackend::new());
    let feed = Arc::new(Feed::default());
    let (host, _home) = host(ScriptedApprovals::new(vec![]), feed, backend.clone());
    let path = tether_scratch::socket_path("stop");
    let server = AgentServer::new(host, path.clone(), "1.2.3");
    server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&path).await;

    let silent = client.request(RUNNING_METHOD, json!({})).await;
    assert_eq!(silent["error"]["code"], -32601);
    let device = |id: &str, registration: Option<&str>, used_by: Option<&str>| RunningDevice {
        id: id.into(),
        name: "Test iPhone".into(),
        os: "iOS 26.3".into(),
        registration: registration.map(str::to_owned),
        used_by: used_by.map(str::to_owned),
        use_id: used_by.map(|_| "second session".into()),
    };
    *backend.running.lock().unwrap() = Some(vec![
        device("FAKE-IPHONE", Some("first"), None),
        device("FAKE-IPAD", None, Some("held by an agent")),
    ]);
    let answer = client.request(RUNNING_METHOD, json!({})).await;
    assert_eq!(
        answer["result"]["devices"],
        json!([
            {"id": "FAKE-IPHONE", "name": "Test iPhone", "os": "iOS 26.3", "registration": "first"},
            {"id": "FAKE-IPAD", "name": "Test iPhone", "os": "iOS 26.3", "used_by": "held by an agent",
             "use_id": "second session"},
        ])
    );
    for wrong in [
        json!({}),
        json!({"id": "FAKE-IPHONE"}),
        json!({"id": 1, "registration": "first"}),
    ] {
        let refused = client.request(STOP_METHOD, wrong).await;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
    let stop = |id: &str, registration: &str| json!({"id": id, "registration": registration});
    let again = client
        .request(STOP_METHOD, stop("FAKE-IPHONE", "second"))
        .await;
    assert_eq!(again["error"]["message"], "it changed.");
    let stopped = client
        .request(STOP_METHOD, stop("FAKE-IPHONE", "first"))
        .await;
    assert_eq!(stopped["result"], json!({}));
    assert_eq!(backend.power(), ["stop FAKE-IPHONE"]);

    // In use: only the use that was listed ends. A `tether` from before the uses had names asks
    // for any of them to end, which ends none.
    *backend.running.lock().unwrap() = Some(vec![device(
        "FAKE-IPHONE",
        Some("third"),
        Some("held by an agent"),
    )]);
    let ending = |more: Value| {
        let mut request = stop("FAKE-IPHONE", "third");
        let more = more.as_object().unwrap().clone();
        request.as_object_mut().unwrap().extend(more);
        request
    };
    for other in [
        json!({}),
        json!({"use_id": "first session"}),
        json!({"end_use": true}),
    ] {
        let refused = client.request(STOP_METHOD, ending(other)).await;
        assert_eq!(refused["error"]["message"], "somebody uses it.");
    }
    let ended = client
        .request(STOP_METHOD, ending(json!({"use_id": "second session"})))
        .await;
    assert_eq!(ended["result"], json!({}));
    assert_eq!(
        backend.power(),
        ["stop FAKE-IPHONE", "stop FAKE-IPHONE ending its use"]
    );
    server.stop().await;
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn handshake_tools_and_calls() {
    let s = setup(vec![]);
    s.server.start().await.unwrap();
    let (mut client, init) = Client::handshake(&s.path).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "tether");
    assert_eq!(init["result"]["serverInfo"]["version"], "1.2.3");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("request_user")
    );

    let tools = client.request("tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    for name in [
        "list_app_permissions",
        "set_ca_debug",
        "simulate_memory_warning",
        "add_media",
        "paste_text",
        "get_camera_feed",
        "list_cameras",
    ] {
        assert!(
            tools.iter().any(|tool| tool["name"] == name),
            "missing {name}"
        );
    }
    let upfront: Vec<_> = tools
        .iter()
        .filter(|tool| tool["_meta"]["anthropic/alwaysLoad"] == true)
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    // This test host has no prompt service, so get_alert must stay hidden.
    assert!(!tools.iter().any(|t| t["name"] == "get_alert"));
    assert_eq!(upfront.len(), 14);
    for name in [
        "list_devices",
        "describe_ui",
        "tap",
        "wait_for",
        "batch",
        "run_steps",
    ] {
        assert!(upfront.contains(&name), "missing upfront tool {name}");
    }
    let deferred = tools.iter().find(|t| t["name"] == "list_cameras").unwrap();
    assert!(deferred["_meta"]["anthropic/alwaysLoad"].is_null());
    let settle = tools.iter().find(|t| t["name"] == "settle").unwrap();
    assert_eq!(settle["annotations"]["readOnlyHint"], true);
    assert_eq!(
        settle["inputSchema"]["properties"]["timeout_ms"]["maximum"],
        30_000
    );
    let tap = tools.iter().find(|t| t["name"] == "tap").unwrap();
    assert_eq!(tap["inputSchema"]["type"], "object");
    assert_eq!(tap["annotations"]["readOnlyHint"], false);

    let tapped = client.call("tap", json!({"label": "Sign In"})).await;
    assert_eq!(text_of(&tapped), "Tapped \"Sign In\" at (201, 295).");
    assert_ne!(tapped["result"]["isError"], true);

    let shot = client.call("screenshot", json!({})).await;
    let content = shot["result"]["content"].as_array().unwrap();
    assert_eq!(content[0]["type"], "image");
    assert_eq!(content[0]["mimeType"], "image/png");
    assert!(
        content[0]["data"]
            .as_str()
            .unwrap()
            .starts_with("iVBORw0KGgo")
    );

    let failed = client.call("tap", json!({"label": "Nowhere"})).await;
    assert_eq!(failed["result"]["isError"], true);

    let invalid = client.call("tap", json!({})).await;
    assert_eq!(invalid["error"]["code"], -32602);
    let unknown = client.call("warp", json!({})).await;
    assert_eq!(unknown["error"]["message"], "Unknown tool \"warp\".");

    // The agent's name comes from the handshake.
    let feed = s.feed.finished();
    assert_eq!(feed[0].client.name, "Test Agent");
    assert_eq!(feed[0].client.version.as_deref(), Some("9.9"));
    s.server.stop().await;
}

/// A model that is never asked anything: these tests only list `run_goal`.
struct NoModel;

#[async_trait::async_trait]
impl tether_core::goal::ModelStarter for NoModel {
    async fn start(
        &self,
        _setup: &tether_core::goal::ModelSetup,
    ) -> Result<Box<dyn tether_core::goal::Conversation>, tether_core::goal::ModelError> {
        Err(tether_core::goal::ModelError::Start(
            "not in this test".into(),
        ))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_goal_and_the_advice_to_use_it_follow_the_agent_that_connects() {
    let s = setup(vec![]);
    let goals = s.server.host().goals.clone();
    goals.set_starter(Some(Arc::new(NoModel)));
    s.server.start().await.unwrap();
    let listed = |tools: &Value| {
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "run_goal")
    };
    // Off by default: nobody is offered it or told about it.
    let (mut client, init) = Client::handshake_as(&s.path, "codex-mcp-client", json!({})).await;
    assert!(!listed(&client.request("tools/list", json!({})).await));
    assert!(
        !init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("run_goal")
    );

    goals.set_enabled(true);
    // A connection made before sees the tool at its next list.
    assert!(listed(&client.request("tools/list", json!({})).await));
    let naming = |source: &str| json!({"experimental": {tether_core::goal::AGENT_CAPABILITY: {"source": source}}});
    for (software, capabilities, offered, advised) in [
        ("claude-code", json!({}), true, false),
        ("codex-mcp-client", json!({}), true, true),
        ("antigravity-client", json!({}), true, true),
        ("test-agent", json!({}), false, false),
        // The `tether` command names the agent that runs it.
        ("tether-cli", json!({}), false, false),
        ("tether-cli", naming("antigravity"), true, true),
        ("tether-cli", naming("someone-else"), false, false),
    ] {
        let (mut client, init) = Client::handshake_as(&s.path, software, capabilities).await;
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert_eq!(
            instructions.contains("call run_goal"),
            advised,
            "{software}"
        );
        assert!(instructions.len() <= tether_core::tools::catalog::INSTRUCTIONS_LIMIT);
        let tools = client.request("tools/list", json!({})).await;
        assert_eq!(listed(&tools), offered, "{software}");
        if offered {
            let tool = tools["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == "run_goal")
                .unwrap();
            assert!(tool["_meta"]["anthropic/alwaysLoad"].is_null());
            assert_eq!(tool["inputSchema"]["required"], json!(["goal"]));
            // The advice is in the tool's own description too, for an agent whose model never
            // sees the instructions.
            let lead = tether_core::tools::catalog::GOAL_DESCRIPTION_LEAD;
            assert_eq!(
                tool["description"].as_str().unwrap().starts_with(lead),
                advised,
                "{software}"
            );
        }
    }
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_never_sends_initialize_is_known_by_what_its_requests_carry() {
    let s = setup(vec![]);
    let goals = s.server.host().goals.clone();
    goals.set_starter(Some(Arc::new(NoModel)));
    goals.set_enabled(true);
    s.server.start().await.unwrap();
    let listed = |tools: &Value| {
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "run_goal")
    };
    for (software, offered, advised) in [
        ("claude-code", true, false),
        ("antigravity-client", true, true),
        ("test-agent", false, false),
    ] {
        // It opens with server/discover, which is where it gets the instructions.
        let meta = Client::inline_meta(software, "Test Agent");
        let mut client = Client::connect(&s.path).await;
        let discovered = client
            .request("server/discover", json!({"_meta": meta}))
            .await;
        let instructions = discovered["result"]["instructions"].as_str().unwrap();
        assert_eq!(
            instructions.contains("call run_goal"),
            advised,
            "{software}"
        );
        let tools = client.request("tools/list", json!({"_meta": meta})).await;
        assert_eq!(listed(&tools), offered, "{software}");

        // One that lists the tools without discovering first is known all the same.
        let mut client = Client::connect(&s.path).await;
        let tools = client.request("tools/list", json!({"_meta": meta})).await;
        assert_eq!(listed(&tools), offered, "{software} without discover");
        let description = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "run_goal")
            .map(|tool| tool["description"].as_str().unwrap().to_owned())
            .unwrap_or_default();
        assert_eq!(
            description.starts_with(tether_core::tools::catalog::GOAL_DESCRIPTION_LEAD),
            advised,
            "{software} without discover"
        );
    }

    // Its name reaches the activity feed, as a name from initialize does.
    let mut client = Client::connect(&s.path).await;
    let meta = Client::inline_meta("claude-code", "Test Agent");
    let response = client
        .request(
            "tools/call",
            json!({"name": "list_devices", "arguments": {}, "_meta": meta}),
        )
        .await;
    assert!(response["error"].is_null(), "{response}");
    let feed = s.feed.finished();
    let last = feed.last().expect("the call is in the feed");
    assert_eq!(last.client.name, "Test Agent");
    assert_eq!(last.client.version.as_deref(), Some("9.9"));
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn inline_client_is_named_in_activity_and_approval_without_initialize() {
    let s = setup(vec![Some(ApprovalDecision::Deny)]);
    s.server.start().await.unwrap();
    let mut client = Client::connect(&s.path).await;
    let meta = Client::inline_meta("claude-code", "Claude Code");
    for method in ["server/discover", "tools/list"] {
        let response = client.request(method, json!({"_meta": meta})).await;
        assert!(response["error"].is_null(), "{response}");
    }
    let denied = client
        .request(
            "tools/call",
            json!({
                "_meta": meta, "name": "open_url", "arguments": {"url": "https://example.com"}
            }),
        )
        .await;
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let feed = s.feed.finished();
    assert_eq!(feed[0].client.name, "Claude Code");
    assert_eq!(feed[0].client.version.as_deref(), Some("9.9"));
    assert_eq!(s.approvals.asked.lock().unwrap()[0].client, feed[0].client);
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unnamed_inline_client_stays_unidentified_and_needs_metadata_on_every_call() {
    let s = setup(vec![]);
    s.server.start().await.unwrap();
    let mut client = Client::connect(&s.path).await;
    let listed = client
        .request(
            "tools/call",
            json!({
                "_meta": Client::inline_meta(" ", ""), "name": "list_devices", "arguments": {}
            }),
        )
        .await;
    assert!(text_of(&listed).starts_with("id | name"));
    assert_eq!(s.feed.finished()[0].client.name, "Unknown agent");
    let missing = client.call("list_devices", json!({})).await;
    assert_eq!(missing["error"]["code"], -32602, "{missing}");
    assert_eq!(s.feed.finished().len(), 1);
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_inline_call_cannot_share_a_session_grant_with_another_agent() {
    let s = setup(vec![Some(ApprovalDecision::AllowForSession)]);
    s.server.start().await.unwrap();
    let mut client = Client::connect(&s.path).await;
    let params = |name, title| {
        json!({
            "_meta": Client::inline_meta(name, title),
            "name": "open_url", "arguments": {"url": "https://example.com"}
        })
    };
    let opened = client
        .request("tools/call", params("test-agent", " "))
        .await;
    assert_eq!(text_of(&opened), "Opened https://example.com.");
    assert_eq!(s.feed.finished()[0].client.name, "test-agent");
    for changed in [params("other", "test-agent"), params("test-agent", "Other")] {
        let refused = client.request("tools/call", changed).await;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
    let again = client.request("tools/call", params("test-agent", "")).await;
    assert_eq!(text_of(&again), "Opened https://example.com.");
    assert_eq!(s.feed.finished().len(), 2);
    assert_eq!(s.approvals.asked.lock().unwrap().len(), 1);
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pending_approval_is_withdrawn_when_the_agent_disconnects() {
    let s = setup(vec![None]);
    s.server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&s.path).await;
    client
        .send_request(
            "tools/call",
            json!({"name": "open_url", "arguments": {"url": "https://example.com"}}),
        )
        .await;
    eventually(|| !s.approvals.asked.lock().unwrap().is_empty()).await;
    let started = std::time::Instant::now();
    drop(client);
    eventually(|| s.approvals.withdrawn.load(Ordering::SeqCst) == 1).await;
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "took {:?}",
        started.elapsed()
    );
    eventually(|| {
        s.feed
            .finished()
            .last()
            .is_some_and(|a| a.outcome == ActivityOutcome::Failed("Cancelled".into()))
    })
    .await;
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 0 }).await;
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_notification_withdraws_a_pending_approval() {
    let s = setup(vec![None]);
    s.server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&s.path).await;
    let id = client
        .send_request(
            "tools/call",
            json!({"name": "open_url", "arguments": {"url": "maps://"}}),
        )
        .await;
    eventually(|| !s.approvals.asked.lock().unwrap().is_empty()).await;
    client
        .send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id, "reason": "test"}}))
        .await;
    eventually(|| s.approvals.withdrawn.load(Ordering::SeqCst) == 1).await;
    // The connection is still good.
    let listed = client.call("list_devices", json!({})).await;
    assert!(text_of(&listed).starts_with("id | name"));
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn approvals_and_handoff_over_the_wire() {
    let s = setup(vec![
        Some(ApprovalDecision::Deny),
        Some(ApprovalDecision::AllowOnce),
    ]);
    s.server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&s.path).await;
    let denied = client
        .call("open_url", json!({"url": "https://example.com"}))
        .await;
    assert_eq!(denied["result"]["isError"], true);
    assert_eq!(
        text_of(&denied),
        "The user declined to open https://example.com."
    );
    let allowed = client
        .call("open_url", json!({"url": "https://example.com"}))
        .await;
    assert_eq!(text_of(&allowed), "Opened https://example.com.");
    assert_eq!(
        s.approvals.asked.lock().unwrap()[0].client.name,
        "Test Agent"
    );
    let handed = client
        .call(
            "request_user",
            json!({"message": "Sign in with your Apple Account"}),
        )
        .await;
    assert!(text_of(&handed).starts_with("The user says it is done."));
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn several_agents_work_at_once() {
    let s = setup(vec![]);
    s.server.start().await.unwrap();
    let (mut first, _) = Client::handshake(&s.path).await;
    let (mut second, _) = Client::handshake(&s.path).await;
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 2 }).await;
    let (a, b) = tokio::join!(
        first.call("list_apps", json!({})),
        second.call("describe_ui", json!({}))
    );
    assert!(text_of(&a).contains("Notes Demo"));
    assert!(text_of(&b).contains("Sign In"));
    drop(first);
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 1 }).await;
    s.server.stop().await;
    // Stopping closes the remaining connection.
    let closed = tokio::time::timeout(Duration::from_secs(3), second.lines.next_line())
        .await
        .unwrap();
    assert!(matches!(closed, Ok(None) | Err(_)));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_start_restart_and_the_state_file() {
    let s = setup(vec![]);
    // Created: the app is up, the server off.
    assert_eq!(read_state(&s.path).unwrap().server, ServerSwitch::Off);
    assert_eq!(host_state(&s.path), HostState::ServerOff);

    s.server.start().await.unwrap();
    s.server.start().await.unwrap(); // already running: nothing happens
    assert_eq!(read_state(&s.path).unwrap().server, ServerSwitch::On);
    assert_eq!(read_state(&s.path).unwrap().pid, std::process::id() as i32);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&s.path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // A second server on the same socket refuses to steal it, and leaves the state alone.
    let other = setup(vec![]);
    let (host2, _) = host(
        other.approvals.clone(),
        other.feed.clone(),
        Arc::new(FakeBackend::new()),
    );
    let owner = read_state(&s.path).unwrap();
    let rival = AgentServer::new(host2, s.path.clone(), "0");
    assert_eq!(read_state(&s.path).unwrap(), owner);
    assert!(matches!(
        rival.start().await,
        Err(SocketError::AlreadyRunning(_))
    ));
    assert!(matches!(rival.status(), ServerStatus::Failed(_)));
    rival.stop().await;
    assert_eq!(rival.status(), ServerStatus::Stopped);
    assert_eq!(read_state(&s.path).unwrap(), owner);
    assert!(s.path.exists());

    s.server.stop().await;
    assert!(!s.path.exists());
    assert_eq!(read_state(&s.path).unwrap().server, ServerSwitch::Off);
    assert!(UnixStream::connect(&s.path).await.is_err());

    // Restart.
    s.server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&s.path).await;
    assert!(text_of(&client.call("list_devices", json!({})).await).starts_with("id | name"));
    s.server.stop().await;
    s.server.start().await.unwrap();
    let (mut client, _) = Client::handshake(&s.path).await;
    assert!(text_of(&client.call("list_devices", json!({})).await).starts_with("id | name"));
    s.server.stop().await;

    let statuses = s.feed.statuses.lock().unwrap().clone();
    assert_eq!(
        statuses.first(),
        Some(&ServerStatus::Running { client_count: 0 })
    );
    assert_eq!(statuses.last(), Some(&ServerStatus::Stopped));
    assert_eq!(
        statuses
            .iter()
            .filter(|s| **s == ServerStatus::Stopped)
            .count(),
        3
    );
    assert!(statuses.contains(&ServerStatus::Running { client_count: 1 }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_is_getting_ready_says_so_until_it_listens_or_gives_up() {
    let starting = |path: &std::path::Path| {
        let (host, _) = host(
            ScriptedApprovals::new(vec![]),
            Arc::new(Feed::default()),
            Arc::new(FakeBackend::new()),
        );
        AgentServer::starting(host, path.to_path_buf(), "1")
    };
    let path = tether_scratch::socket_path("server");
    let server = starting(&path);
    assert_eq!(host_state(&path), HostState::Preparing);
    assert!(!path.exists());
    server.start().await.unwrap();
    assert_eq!(host_state(&path), HostState::Starting);

    // One that finds the socket taken leaves the owner's state alone.
    let owner = read_state(&path).unwrap();
    let late = starting(&path);
    assert!(late.start().await.is_err());
    late.stop().await;
    assert_eq!(read_state(&path).unwrap(), owner);
    server.stop().await;
    assert_eq!(host_state(&path), HostState::ServerOff);

    // Stopped before it listened.
    let server = starting(&path);
    assert_eq!(host_state(&path), HostState::Preparing);
    server.stop().await;
    assert_eq!(host_state(&path), HostState::ServerOff);

    // Failed to listen: a folder is in the socket's place.
    let server = starting(&path);
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("file"), b"").unwrap();
    assert!(server.start().await.is_err());
    assert_eq!(host_state(&path), HostState::ServerOff);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_leaves_the_state_of_another_that_is_getting_ready() {
    let path = tether_scratch::socket_path("server");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut other = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let mut state = ServerState::starting();
    state.pid = other.id() as i32;
    state.process_started = None;
    write_state(&path, &state).unwrap();

    let new = || {
        let (host, _) = host(
            ScriptedApprovals::new(vec![]),
            Arc::new(Feed::default()),
            Arc::new(FakeBackend::new()),
        );
        AgentServer::new(host, path.clone(), "1")
    };
    let server = new();
    server.stop().await;
    assert_eq!(read_state(&path).unwrap(), state);

    // Gone: its word counts for nothing.
    other.kill().unwrap();
    other.wait().unwrap();
    let _server = new();
    assert_eq!(read_state(&path).unwrap().pid, std::process::id() as i32);
    assert_eq!(host_state(&path), HostState::ServerOff);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_is_too_long_fails_to_start() {
    let approvals = ScriptedApprovals::new(vec![]);
    let feed = Arc::new(Feed::default());
    let (host, _) = host(approvals, feed.clone(), Arc::new(FakeBackend::new()));
    let path = std::path::PathBuf::from(format!("/tmp/{}/mcp.sock", "y".repeat(120)));
    let server = AgentServer::new(host, path.clone(), "1");
    assert!(matches!(
        server.start().await,
        Err(SocketError::PathTooLong { .. })
    ));
    assert!(!path.parent().unwrap().exists());
    assert!(matches!(
        feed.statuses.lock().unwrap().last(),
        Some(ServerStatus::Failed(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnect_all_ends_calls_in_flight_and_the_server_keeps_accepting() {
    let s = setup(vec![None, None]);
    s.server.start().await.unwrap();
    let (mut first, _) = Client::handshake(&s.path).await;
    let (mut second, _) = Client::handshake(&s.path).await;
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 2 }).await;
    // Each agent waits for the person to answer a question.
    for client in [&mut first, &mut second] {
        client
            .send_request(
                "tools/call",
                json!({"name": "open_url", "arguments": {"url": "https://example.com"}}),
            )
            .await;
    }
    eventually(|| s.approvals.asked.lock().unwrap().len() == 2).await;

    let started = std::time::Instant::now();
    s.server.disconnect_all().await;

    // The questions are withdrawn, the calls end as cancelled, and both connections close.
    eventually(|| s.approvals.withdrawn.load(Ordering::SeqCst) == 2).await;
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "took {:?}",
        started.elapsed()
    );
    eventually(|| {
        let feed = s.feed.finished();
        feed.len() == 2
            && feed
                .iter()
                .all(|a| a.outcome == ActivityOutcome::Failed("Cancelled".into()))
    })
    .await;
    // (A connection may say "Cancelled." for its call before it closes.)
    for client in [&mut first, &mut second] {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(3), client.lines.next_line())
                .await
                .expect("the connection closes");
            if matches!(line, Ok(None) | Err(_)) {
                break;
            }
        }
    }
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 0 }).await;

    // Still listening: an agent connects again and works.
    assert!(s.path.exists());
    let (mut again, _) = Client::handshake(&s.path).await;
    let listed = again.call("list_devices", json!({})).await;
    assert!(text_of(&listed).starts_with("id | name"));
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 1 }).await;
    // Disconnecting again closes that one too, and does nothing when nobody is connected.
    s.server.disconnect_all().await;
    eventually(|| s.server.status() == ServerStatus::Running { client_count: 0 }).await;
    s.server.disconnect_all().await;
    s.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnect_all_without_a_running_server_does_nothing() {
    let s = setup(vec![]);
    s.server.disconnect_all().await;
    assert_eq!(s.server.status(), ServerStatus::Stopped);
    s.server.start().await.unwrap();
    s.server.disconnect_all().await;
    assert_eq!(s.server.status(), ServerStatus::Running { client_count: 0 });
    s.server.stop().await;
}

impl Client {
    /// The next message from the server, whatever it is.
    async fn next_message(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("a message in time")
            .unwrap()
            .expect("the connection stays open");
        serde_json::from_str(&line).unwrap()
    }

    async fn handshake_with(path: &std::path::Path, capabilities: Value) -> Self {
        let mut client = Self::connect(path).await;
        client
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": capabilities,
                    "clientInfo": {"name": "tether-cli", "version": "9.9"}
                }),
            )
            .await;
        client
            .send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        client
    }
}

/// A host with nobody to ask (a detached daemon) asks the terminal of a client that declared one,
/// over the client's own connection, and refuses honestly for a client that did not.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_nobody_asks_the_callers_terminal_over_the_wire() {
    let s = setup(vec![Some(ApprovalDecision::NobodyToAsk); 3]);
    s.server.start().await.unwrap();
    let mut cli = Client::handshake_with(
        &s.path,
        json!({"experimental": {tether_core::terminal::CAPABILITY: {}}}),
    )
    .await;
    for (reply, expected) in [
        ("yes", "Opened https://example.com."),
        ("no", "The user declined to open https://example.com."),
    ] {
        let id = cli
            .send_request(
                "tools/call",
                json!({"name": "open_url", "arguments": {"url": "https://example.com"}}),
            )
            .await;
        // The caller is told a question went out, then the host's "nobody here" sends it on.
        let notice = cli.next_message().await;
        assert_eq!(notice["method"], tether_core::terminal::ASKING);
        assert!(notice.get("id").is_none());
        let question = cli.next_message().await;
        assert_eq!(question["method"], tether_core::terminal::METHOD);
        assert_eq!(question["params"]["kind"], "approve");
        assert_eq!(question["params"]["tool"], "open_url");
        assert!(
            question["params"]["title"]
                .as_str()
                .unwrap()
                .starts_with("Open https://example.com on ")
        );
        cli.send(json!({"jsonrpc": "2.0", "id": question["id"], "result": {"answer": reply}}))
            .await;
        assert_eq!(text_of(&cli.response(id).await), expected);
    }

    // An agent's client, even one that shows MCP forms, did not declare a terminal: no question is
    // sent to it, and it is told nobody was there.
    let mut agent = Client::handshake_with(&s.path, json!({"elicitation": {}})).await;
    let refused = agent
        .call("open_url", json!({"url": "https://example.com"}))
        .await;
    assert_eq!(refused["result"]["isError"], true);
    let text = text_of(&refused);
    assert!(
        text.starts_with("Nobody is here to approve the request to open https://example.com:"),
        "{text}"
    );
    s.server.stop().await;
}
