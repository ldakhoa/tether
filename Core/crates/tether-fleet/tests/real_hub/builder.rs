//! The copyable script, real CLI and hub, with an empty slot in place of CoreSimulator.
use super::*;
use tether_hub_link::creation::{Entry, Failure, Installed, Offer, Rules};

#[derive(Default)]
struct Slot {
    mac: StandInMac,
    device: Mutex<Option<DeviceSummary>>,
    retired: Mutex<Option<String>>,
    made: AtomicUsize,
}

fn offer() -> Offer {
    Offer {
        entry: Entry {
            name: "Test iPhone".into(),
            platform: "iOS".into(),
            model_key: "apple/iphone-17".into(),
            form: Some("phone".into()),
            os_version: "26.0".into(),
            abi: Some("arm64".into()),
            image: "com.apple.CoreSimulator.SimRuntime.iOS-26-0".into(),
        },
        template: "type".into(),
        runtime: "runtime".into(),
    }
}

#[async_trait]
impl HostActions for Slot {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        unreachable!()
    }
    fn reports_traits(&self) -> bool {
        true
    }
    fn allows_agents(&self) -> bool {
        true
    }
    fn agents_only(&self) -> bool {
        true
    }
    fn single_use(&self) -> bool {
        true
    }
    async fn devices(&self) -> Vec<DeviceSummary> {
        self.device.lock().unwrap().iter().cloned().collect()
    }
    async fn installed(&self) -> Option<Installed> {
        Some(Installed {
            offers: vec![offer()],
            ..Default::default()
        })
    }
    async fn create_device(&self, template: String, runtime: String) -> Result<String, Failure> {
        assert_eq!((template, runtime), (offer().template, offer().runtime));
        self.made.fetch_add(1, Ordering::SeqCst);
        let mut device = self.mac.devices().await.pop().unwrap();
        let entry = offer().entry;
        device.state = "shutdown".into();
        device.traits = entry.traits();
        device.worker_image = Some(entry.image);
        let id = device.id.clone();
        *self.device.lock().unwrap() = Some(device);
        Ok(id)
    }
    async fn boot_created(&self, _: Option<agent::services::ServiceTier>) -> Result<(), Failure> {
        self.device.lock().unwrap().as_mut().unwrap().state = "booted".into();
        Ok(())
    }
    fn discard_created(&self) {
        if let Some(device) = self.device.lock().unwrap().take() {
            *self.retired.lock().unwrap() = Some(device.id);
        }
    }
    fn agent(
        &self,
        device: String,
        size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        self.mac.agent(device, size)
    }
}

fn disposable_slot(fleet: &mut Fleet, unnamed: bool) -> (String, Arc<Slot>) {
    let device = fleet.token("Linux", false);
    let mac = fleet.token_id("Worker");
    let mut policy =
        json!({"pools":[{"mac":mac,"mode":"single_use","tokens":[fleet.token_id("Linux")]}]});
    if !unnamed {
        policy["names"] = json!({"ios-tests":[mac]});
    }
    std::fs::write(
        fleet.state_dir.path().join("device-pools.json"),
        policy.to_string(),
    )
    .unwrap();
    fleet.restart_with(|config| {
        if unnamed {
            config.settings.limits.lease_max = 300;
        }
    });
    let slot = Arc::new(Slot::default());
    let mut config = ConnectorConfig::new(
        fleet.origin(),
        &fleet.host_token,
        fleet._page.local_addr().unwrap(),
    );
    config.load_source = None;
    config.device_poll_interval = Some(Duration::from_millis(50));
    config.sessions = true;
    config.reports_events = true;
    config.creation = Some(
        Rules::parse(r#"{"platform":"ios","models":["apple/iphone-17"],"os":["26.*"]}"#).unwrap(),
    );
    {
        let _guard = fleet.runtime.enter();
        fleet.mac = Some(Connector::start(config, slot.clone()).unwrap());
    }
    let auth = format!("Bearer {device}");
    wait_until(
        Duration::from_secs(20),
        "the empty slot in the catalog",
        || {
            fleet
                .http(
                    "GET",
                    "/api/v1/catalog",
                    &[("authorization", &auth)],
                    Value::Null,
                )
                .2
                .contains("apple/iphone-17")
        },
    );

    (device, slot)
}

#[test]
fn the_cloud_helper_waits_for_its_upload_before_creating_a_simulator_and_releases_it() {
    check_with_helper(&["--pool", "ios-tests"]);
}

#[test]
fn a_no_retention_check_waits_for_the_mac_to_confirm_deletion() {
    check_with_helper(&["--pool", "ios-tests", "--retention", "none"]);
}

#[test]
fn an_unnamed_pool_can_run_a_check_on_a_hub_with_a_five_minute_limit() {
    check_with_helper(&["--any-pool"]);
}

fn check_with_helper(options: &[&str]) {
    let private = options.contains(&"--retention");
    let mut fleet = Fleet::start();
    let unnamed = options.contains(&"--any-pool");
    let (device, slot) = disposable_slot(&mut fleet, unnamed);
    let writer = fleet.issue(json!({"name":"Builder","host":false,"devices":false,"write":true}));
    let agent = fleet.token_id("Linux");
    let project = format!("notes@{}", fleet.token_id("Builder").as_str().unwrap());
    let linux = Machine::new(&fleet, &device);
    let ci = Machine::new(&fleet, &writer);
    let root = linux.root.path();
    // All Git activity stays in the synthetic checkout.
    let git = |args: &[&str]| {
        let output = Command::new("/usr/bin/git")
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_tether-fleet"),
        root.join("tether-fleet"),
    )
    .unwrap();
    std::fs::write(root.join("smoke.yaml"),"version: 1\nname: Welcome\nsteps:\n  - visible: {label: Sign In, exact: true, within: 2}\n").unwrap();
    std::fs::write(root.join(".gitignore"), "tether-fleet\n").unwrap();
    git(&["add", "smoke.yaml", ".gitignore"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "Test",
    ]);
    let revision = git(&["rev-parse", "HEAD"]);
    let builder = |body| {
        let auth = format!("Bearer {writer}");
        let (status, _, text) = fleet.http(
            "POST",
            tether_hub_link::builder::PATH,
            &[("authorization", &auth)],
            body,
        );
        assert_eq!(status, 200, "{text}");
        serde_json::from_str::<Value>(&text).unwrap()["job"].clone()
    };
    let claim = "b".repeat(32);
    let poll =
        json!({"action":"next","project":"notes","claim":claim,"agent":agent,"commit":revision});
    assert!(builder(poll.clone()).is_null());
    // A Linux agent with the CLI needs no source checkout of Tether.
    ci.expect(&["instructions", "cloud", "--export-skill", "skills"], 0);
    let mut child = Command::new("/usr/bin/python3")
        .arg(ci.root.path().join("skills/tether-cloud/scripts/check.py"))
        .args([
            &*project,
            "smoke.yaml",
            "--create",
            "--bundle-id",
            "com.example.notes",
            "--model",
            "apple/iphone-17",
            "--os-version",
            "26.0",
        ])
        .args(options)
        .env_clear()
        .env("HOME", ci.root.path())
        .env("XDG_STATE_HOME", ci.root.path())
        .env("TETHER_HUB_URL", fleet.origin())
        .env("TETHER_HUB_API_TOKEN", &device)
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut job = Value::Null;
    wait_until(Duration::from_secs(10), "a build request", || {
        job = builder(poll.clone());
        !job.is_null() || child.try_wait().unwrap().is_some()
    });
    if job.is_null() {
        panic!(
            "helper ended before request: {}",
            linux.output(child.wait_with_output().unwrap()).1
        );
    }
    assert_eq!(job["commit"], revision);
    let app = ci.root.path().join("Notes.app.zip");
    std::fs::write(&app, simulator_app()).unwrap();
    let client =
        tether_fleet_client::http_client::HttpClient::hub(&fleet.origin(), "--hub", Some(&writer))
            .unwrap();
    let record =
        json!({"id":job["id"],"claim":claim,"commit":revision,"scheme":"Notes","xcode":"Xcode 27"});
    assert_eq!(slot.made.load(Ordering::SeqCst), 0);
    let build = tether_fleet_client::library::upload(
        &client,
        &app,
        &[("label", &revision), ("builder", &record.to_string())],
    )
    .unwrap();
    assert_eq!(build["id"], 1);
    let until = Instant::now() + Duration::from_secs(35);
    while child.try_wait().unwrap().is_none() {
        if private
            && slot.mac.installs.load(Ordering::SeqCst) == 1
            && !slot.mac.held.load(Ordering::SeqCst)
        {
            slot.discard_created();
        }
        if private && let Some(id) = slot.retired.lock().unwrap().take() {
            // Retire the stand-in only after the agent has finished its one hold.
            use tether_hub_link::protocol::{HostEvent, HostEventKind};
            fleet.mac.as_ref().unwrap().report_event(HostEvent {
                event: HostEventKind::Retired,
                at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs() as i64,
                device: Some(id),
                reason: None,
                count: None,
                more: None,
            });
        }
        if Instant::now() >= until {
            child.kill().unwrap();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let result = child.wait_with_output().unwrap();
    let (code, output) = linux.output(result.clone());
    assert_eq!(code, 0, "{output}");
    let progress: Value = serde_json::from_slice(&result.stderr).unwrap();
    let proof: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(progress["requestId"], job["id"]);
    assert_eq!(progress["requestId"], proof["requestId"]);
    assert_eq!(progress["commit"], revision);
    assert_eq!(proof["status"], "passed");
    assert_eq!(proof["build"], 1);
    assert_eq!(
        proof["requestedMaxLeaseSeconds"],
        if unnamed { 300 } else { 1500 }
    );
    if private {
        assert!(proof.get("flow").is_none());
        assert!(!output.contains("Sign In"));
        assert_eq!(proof["cleanup"], "deleted");
    } else {
        assert_eq!(proof["flow"], "Welcome");
        assert_eq!(proof["cleanup"], "released");
    }
    assert_eq!(proof["availability"], "ready");
    assert_eq!(proof["assertions"], 1);
    assert_eq!(proof["commit"], revision);
    assert_eq!(proof["os"], "26.0");
    assert_eq!(proof["device"], "Test iPhone");
    assert_eq!(proof["modelKey"], "apple/iphone-17");
    assert_eq!(proof["deviceAvailability"], "creatable");
    assert_eq!(slot.made.load(Ordering::SeqCst), 1);
    assert_eq!(slot.mac.installs.load(Ordering::SeqCst), 1);
    wait_until(Duration::from_secs(5), "simulator released", || {
        !slot.mac.held.load(Ordering::SeqCst)
    });
}

/// Exercise the stdio boundary exactly like a generic MCP host. No agent SDK.
struct Client {
    child: std::process::Child,
    receiver: std::sync::mpsc::Receiver<String>,
    counter: u32,
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(machine: &Machine, args: &[&str]) -> Self {
        use std::io::{BufRead, BufReader};
        let mut child = machine
            .fleet(&["mcp"])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (send, receiver) = std::sync::mpsc::channel();
        let out = child.stdout.take().unwrap();
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            receiver,
            counter: 0,
        };
        let hello=client.ask("initialize",json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
        assert!(
            hello["result"]["serverInfo"]["name"] == "tether-fleet",
            "{hello}"
        );
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }
    fn send(&mut self, data: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{data}").unwrap();
    }
    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.counter += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.counter,"method":method,"params":params}));
        loop {
            let line = self.receiver.recv_timeout(Duration::from_secs(15)).unwrap();
            let result: Value = serde_json::from_str(&line).unwrap();
            if result["id"] == self.counter {
                return result;
            }
        }
    }
    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.ask("tools/call", json!({"name":tool,"arguments":arguments}))
    }
    fn result(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.call(tool, arguments);
        assert!(
            reply["error"].is_null() && reply["result"]["isError"] != true,
            "{reply}"
        );
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}

#[test]
fn mcp_build_access_is_explicit_independent_and_pinned_across_reconnects() {
    let fleet = Fleet::start();
    let token = fleet.token("Agent", false);
    let writer = fleet.issue(json!({"name":"Mac","host":false,"devices":false,"write":true}));
    let agent = Machine::new(&fleet, &token);
    let mac = fleet.token_id("Mac");
    let address = |name: &str| format!("{name}@{}", mac.as_str().unwrap());
    let project = address("notes");
    let sha = "c".repeat(40);
    let mut reader = Client::start(&agent, &[]);
    assert!(
        !reader.ask("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "request_build")
    );
    let unavailable = reader.call("request_build", json!({"id":"a".repeat(32),"commit":sha}));
    assert!(
        unavailable["error"].is_object() || unavailable["result"]["isError"] == true,
        "{unavailable}"
    );
    let mut client = Client::start(&agent, &["--build-project", &project]);
    let catalog = client.ask("tools/list", json!({}));
    let tools = catalog["result"]["tools"].as_array().unwrap();
    assert!(!tools.iter().any(|tool| tool["name"] == "connect_device"));
    for (name, read) in [
        ("get_build_access", true),
        ("request_build", false),
        ("get_build_request", true),
        ("cancel_build", false),
    ] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], read);
    }
    let access = client.result("get_build_access", json!({}));
    assert_eq!(access["agentId"], fleet.token_id("Agent"));
    assert_eq!(access["project"], project);
    assert_eq!(access["availability"], "notSeen");
    assert_eq!(
        client.result("get_build_access", json!({"commit":sha}))["availability"],
        "notSeen"
    );
    assert!(!access.to_string().contains(&token) && !access.to_string().contains(&writer));
    let id = &access["id"];
    for bad in [
        json!({"id":id,"commit":"HEAD"}),
        json!({"id":id,"commit":sha,"project":address("other")}),
        json!({"id":id,"commit":sha,"command":"make"}),
    ] {
        let refusal = client.call("request_build", bad);
        assert!(
            refusal["error"].is_object() || refusal["result"]["isError"] == true,
            "{refusal}"
        );
    }
    let request = json!({"commit":sha,"id":id});
    let queued = client.result("request_build", request.clone());
    assert_eq!(
        queued,
        json!({"id":id,"project":project,"commit":sha,"state":"queued"})
    );
    drop(client);
    let mut other = Client::start(&agent, &["--build-project", &address("other")]);
    for name in ["get_build_request", "cancel_build"] {
        let refusal = other.call(name, json!({"id":id}));
        assert_eq!(refusal["result"]["isError"], true, "{refusal}");
    }
    let mut resumed = Client::start(&agent, &["--build-project", &project]);
    assert_eq!(resumed.result("request_build", request), queued);
    assert_eq!(
        resumed.result("get_build_request", json!({"id":id})),
        queued
    );
    let cancelled = resumed.result("cancel_build", json!({"id":id}));
    assert_eq!(cancelled["reason"], "cancelled");
    let json = agent.expect(&["builder", "status", id.as_str().unwrap(), "--json"], 2);
    assert_eq!(
        serde_json::from_str::<Value>(&json).unwrap()["job"],
        cancelled
    );
}

#[test]
fn a_shell_can_pause_for_a_private_viewer_before_installing_and_checking_a_build() {
    let mut fleet = Fleet::start();
    let (device, slot) = disposable_slot(&mut fleet, false);
    let writer = fleet.issue(json!({"name":"CI","host":false,"devices":false,"write":true}));
    let ci = Machine::new(&fleet, &writer);
    std::fs::write(ci.root.path().join("Notes.app.zip"), simulator_app()).unwrap();
    ci.expect(&["builds", "upload", "Notes.app.zip"], 0);

    let shell = Machine::new(&fleet, &device);
    let command = |args: &[&str]| -> Value {
        let (code, text) = shell.output(shell.fleet(args).arg("--json").output().unwrap());
        assert_eq!(code, 0, "{text}");
        serde_json::from_str(&text).unwrap()
    };
    let hold = command(&[
        "device",
        "connect",
        "check",
        "--platform",
        "ios",
        "--kind",
        "simulator",
        "--pool",
        "ios-tests",
        "--model",
        "apple/iphone-17",
        "--os-version",
        "26.0",
        "--capabilities",
        "single_use",
        "--create",
        "--boot",
        "--allow-installs",
        "--no-run",
        "--lease-seconds",
        "300",
        "--watch-private",
    ]);
    assert_eq!(hold["watchAudience"], "owner");
    assert!(
        hold["watchUrl"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{}/watch#", fleet.origin()))
    );
    assert_eq!(slot.mac.installs.load(Ordering::SeqCst), 0);

    // A later shell command must still name the session the viewer saw.
    let resumed = shell.status("check");
    let booking = hold["bookingId"].as_str().unwrap();
    assert_eq!(resumed["bookingId"], booking);
    assert_eq!(resumed["sessionId"], hold["sessionId"]);
    assert_eq!(resumed["state"], "held");
    command(&["device", "install", "1", "--name", "check"]);
    command(&["device", "launch", "--build", "1", "--name", "check"]);
    std::fs::write(
        shell.root.path().join("smoke.yaml"),
        "steps: [{visible: {label: Sign In}}]\n",
    )
    .unwrap();
    let run = command(&[
        "device",
        "flow",
        "smoke.yaml",
        "--build",
        "1",
        "--name",
        "check",
    ]);
    let result: Value = serde_json::from_str(run["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["status"], "passed");
    assert_eq!(result["steps"][0]["name"], "visible");
    assert_eq!(slot.mac.installs.load(Ordering::SeqCst), 1);
    command(&["device", "disconnect", "check"]);
    wait_until(Duration::from_secs(10), "shell booking released", || {
        command(&["bookings", "status", booking])["release"]["state"] == "done"
    });
}

#[test]
fn private_watch_stays_private_for_both_a_cli_hold_and_an_mcp_client() {
    let mut fleet = Fleet::start();
    let token = fleet.token("Agent", false);
    fleet.connect_mac(&token);
    let machine = Machine::new(&fleet, &token);
    machine.connect("owner", &["--watch-private"]);
    let hold = machine.status("owner");
    assert_eq!(hold["watchAudience"], "owner");
    assert_eq!(hold["permissions"], json!(["watch-private"]));
    let watch = format!("{}/watch#", fleet.origin());
    assert!(hold["watchUrl"].as_str().unwrap().starts_with(&watch));
    machine.expect(&["device", "disconnect", "owner"], 0);
    wait_until(Duration::from_secs(10), "CLI released", || {
        !fleet.stand_in.held.load(Ordering::SeqCst)
    });
    let mut client = Client::start(
        &machine,
        &["--allow-devices", "--watch-private", "--allow-installs"],
    );
    let catalog = client.ask("tools/list", json!({}));
    let tools = catalog["result"]["tools"].as_array().unwrap();
    let description = tools
        .iter()
        .find(|tool| tool["name"] == "connect_device")
        .unwrap();
    assert!(
        description["description"]
            .as_str()
            .unwrap()
            .contains("signed-in device token owner")
    );
    assert!(description["inputSchema"]["properties"]["preloadBuildId"].is_null());
    assert!(!tools.iter().any(|tool| tool["name"] == "screenshot"));
    let listing = client.result("list_devices", json!({}));
    let item = &listing["items"][0];
    let hold = client.result(
        "connect_device",
        json!({"sessionId":item["sessionId"],"revision":item["revision"]}),
    );
    assert_eq!(hold["watchAudience"], "owner");
    assert!(hold["watchUrl"].as_str().unwrap().starts_with(&watch));
    assert_eq!(hold["sharingVerifiedFlows"], false);
    let reply = client.call("disconnect_device", json!({"sessionId":hold["sessionId"]}));
    assert!(
        reply["error"].is_null() && reply["result"]["isError"] != true,
        "{reply}"
    );
    wait_until(Duration::from_secs(10), "MCP released", || {
        !fleet.stand_in.held.load(Ordering::SeqCst)
    });
}
