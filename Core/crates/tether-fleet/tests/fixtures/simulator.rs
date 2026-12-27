//! Exercise a real hub, worker and clients with a disposable fake launcher.
use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

struct Worker(std::process::Child);

impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn start(machine: &Machine, fleet: &Fleet, allow: &str) -> Worker {
    start_with_idle(machine, fleet, allow, "30s")
}

fn start_with_idle(machine: &Machine, fleet: &Fleet, allow: &str, idle: &str) -> Worker {
    let root = machine.root.path().canonicalize().unwrap();
    let launcher = root.join("simulator");
    fs::write(&launcher, include_str!("simulator.py")).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
    for folder in ["pool", "pool/1", "pool/1/.tether-ios-only"] {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    Worker(
        machine
            .fleet(&[
                "worker",
                "serve",
                "--json",
                "--hub",
                &fleet.origin(),
                "--idle",
                idle,
                "--load-limit",
                "off",
                "--state-dir",
                root.join("state").to_str().unwrap(),
                "--fleet-worker-pool",
                root.join("pool").to_str().unwrap(),
                "--x86sim",
                launcher.to_str().unwrap(),
                "--x86sim-model",
                "iPhone 17 Pro",
                "--x86sim-os",
                "27.2",
                "--allow",
                allow,
            ])
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("TETHER_HUB_TOKEN", &fleet.host_token)
            .env("TETHER_FLEET_TEST_PRESSURE", "1")
            .stdout(fs::File::create(root.join("worker.jsonl")).unwrap())
            .spawn()
            .unwrap(),
    )
}

#[test]
fn x86sim_two_leases_get_different_clean_devices() {
    let fleet = Fleet::start();
    let token = fleet.token("Device", false);
    let writer = fleet.issue(json!({"name":"Build","host":false,"devices":false,"write":true}));
    let ci = Machine::new(&fleet, &writer);
    let app = ci.root.path().join("Notes.app.zip");
    fs::write(&app, simulator_app()).unwrap();
    ci.expect(&["builds", "upload", app.to_str().unwrap()], 0);
    let machine = Machine::new(&fleet, &token);
    let root = machine.root.path();
    let other = root.join("device-a64-unrelated");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("name"), "Unrelated").unwrap();
    let mut previous = String::new();
    for name in ["first", "second"] {
        let allow = if name == "first" {
            "launch_app,install_app"
        } else {
            "launch_app"
        };
        let mut worker = start(&machine, &fleet, allow);
        fleet.wait_for_device(&token);
        let current = fs::read_to_string(root.join("state/X86SimDevice")).unwrap();
        assert_ne!(current, previous);
        previous = current;
        machine.expect(
            &[
                "device",
                "connect",
                name,
                "--platform",
                "ios",
                "--tag",
                "x86sim",
                "--allow-screenshots",
                "--allow-installs",
            ],
            0,
        );
        assert!(
            machine
                .expect(&["device", "elements", "--name", name], 0)
                .contains("Sign In")
        );
        machine.expect(&["device", "tap", "Sign In", "--name", name], 0);
        assert!(
            machine
                .expect(&["device", "elements", "--name", name], 0)
                .contains("Done")
        );
        machine.expect(&["device", "type", "Hello world", "--name", name], 0);
        let install = ["device", "install", "1", "--name", name];
        if name == "first" {
            machine.expect(&install, 0);
            machine.expect(
                &["device", "launch", "com.example.notes", "--name", name],
                0,
            );
        } else {
            let (status, refusal) = machine.output(machine.fleet(&install).output().unwrap());
            assert_ne!(status, 0);
            assert!(refusal.contains("does not allow installs"), "{refusal}");
        }
        let shot = root.join(format!("{name}.png"));
        machine.expect(
            &[
                "device",
                "screenshot",
                shot.to_str().unwrap(),
                "--name",
                name,
            ],
            0,
        );
        assert!(fs::read(shot).unwrap().starts_with(b"\x89PNG"));
        machine.expect(&["device", "disconnect", name], 0);
        wait_until(Duration::from_secs(20), "worker retirement", || {
            worker.0.try_wait().unwrap().is_some()
        });
        assert!(worker.0.wait().unwrap().success());
        assert!(!root.join("state/X86SimDevice").exists());
        assert!(!root.join("pool/1/.tether-occupied").exists());
        assert!(
            !root
                .join(format!("device-a64-{}", previous.to_lowercase()))
                .exists()
        );
        assert_eq!(fs::read_to_string(other.join("name")).unwrap(), "Unrelated");
        let events = fs::read_to_string(root.join("events")).unwrap();
        assert_eq!(
            events.matches("\"install\"").count(),
            1,
            "only the approved install ran"
        );
    }
}

#[test]
fn x86sim_cleanup_is_verified_before_releasing_capacity() {
    let fleet = Fleet::start();
    let token = fleet.token("Device", false);
    let machine = Machine::new(&fleet, &token);
    let root = machine.root.path();
    let occupied = root.join("pool/1/.tether-occupied");
    let record = root.join("state/X86SimDevice");
    for fault in [
        "schema",
        "reject-model",
        "reject-os",
        "reject",
        "boot",
        "wrong",
        "truncated",
        "keep",
    ] {
        fs::write(root.join("fault"), fault).unwrap();
        let mut worker = start(&machine, &fleet, "launch_app");
        if fault == "keep" {
            fleet.wait_for_device(&token);
            machine.expect(
                &[
                    "device",
                    "connect",
                    "held",
                    "--platform",
                    "ios",
                    "--tag",
                    "x86sim",
                ],
                0,
            );
            machine.expect(&["device", "disconnect", "held"], 0);
        }
        wait_until(Duration::from_secs(20), "failed worker stops", || {
            worker.0.try_wait().unwrap().is_some()
        });
        assert_eq!(worker.0.wait().unwrap().code(), Some(1));
        assert_eq!(record.exists(), fault == "keep");
        assert_eq!(occupied.exists(), fault == "keep");
        if fault.starts_with("reject") {
            let log = fs::read_to_string(root.join("events")).unwrap();
            assert!(log.contains("\"create\"") && !log.contains("\"delete\""));
        }
        if fault == "schema" {
            assert!(
                !fs::read_to_string(root.join("events"))
                    .unwrap()
                    .contains("create")
            );
        }
    }
    let before = fs::read(root.join("events")).unwrap();
    fs::remove_file(root.join("fault")).unwrap();
    let mut blocked = start(&machine, &fleet, "launch_app");
    assert_eq!(blocked.0.wait().unwrap().code(), Some(1));
    assert_eq!(before, fs::read(root.join("events")).unwrap());
    assert!(occupied.exists() && record.exists());
}

#[test]
fn x86sim_closes_unused_workers_on_stop_during_boot_and_on_idle() {
    use rustix::process::{Pid, Signal, kill_process};
    let fleet = Fleet::start();
    let token = fleet.token("Device", false);
    let machine = Machine::new(&fleet, &token);
    let root = machine.root.path();
    fs::write(root.join("fault"), "stall-wait").unwrap();
    let mut worker = start(&machine, &fleet, "launch_app");
    wait_until(Duration::from_secs(10), "boot in progress", || {
        root.join("pending").exists()
    });
    let pid = Pid::from_raw(worker.0.id().try_into().unwrap()).unwrap();
    kill_process(pid, Signal::TERM).unwrap();
    wait_until(Duration::from_secs(8), "interrupted boot cleanup", || {
        worker.0.try_wait().unwrap().is_some()
    });
    assert!(worker.0.wait().unwrap().success());
    assert!(!root.join("state/X86SimDevice").exists());
    assert!(!root.join("pool/1/.tether-occupied").exists());
    let events = fs::read_to_string(root.join("worker.jsonl")).unwrap();
    assert!(!events.contains("\"event\":\"started\""), "{events}");
    fs::remove_file(root.join("fault")).unwrap();
    let mut idle = start_with_idle(&machine, &fleet, "launch_app", "10s");
    fleet.wait_for_device(&token);
    wait_until(Duration::from_secs(20), "idle worker cleanup", || {
        idle.0.try_wait().unwrap().is_some()
    });
    assert!(idle.0.wait().unwrap().success());
    assert!(!root.join("state/X86SimDevice").exists());
    assert!(!root.join("pool/1/.tether-occupied").exists());
    let log = fs::read_to_string(root.join("events")).unwrap();
    assert_eq!(log.matches("\"create\"").count(), 2);
    assert_eq!(log.matches("\"delete\"").count(), 2);
}

#[test]
fn x86sim_mcp_uses_the_granted_session_and_retires_on_disconnect() {
    use std::io::{BufRead, BufReader};

    let mut fleet = Fleet::start();
    let token = fleet.token("Pilot", false);
    let other = fleet.token("Ordinary", false);
    let policy = json!([{"mac":fleet.token_id("Worker"), "mode":"single_use",
            "tokens":[fleet.token_id("Pilot")]}]);
    fs::write(
        fleet.state_dir.path().join("device-pools.json"),
        policy.to_string(),
    )
    .unwrap();
    fleet.restart();
    let machine = Machine::new(&fleet, &token);
    let mut worker = start(&machine, &fleet, "launch_app");
    fleet.wait_for_device(&token);
    let list = |key: &str| {
        let (code, _, body) = fleet.http(
            "GET",
            "/api/v1/devices",
            &[("authorization", &format!("Bearer {key}"))],
            Value::Null,
        );
        assert_eq!(code, 200);
        serde_json::from_str::<Value>(&body).unwrap()["items"].clone()
    };
    assert_eq!(list(&other), json!([]));
    let row = &list(&token)[0];
    assert_eq!(row["tags"], json!(["x86sim"]));
    let session = row["sessionId"].as_str().unwrap();
    let revision = row["revision"].as_str().unwrap();
    for path in [
        format!("/api/v1/devices/{session}?revision={revision}"),
        format!("/api/v1/sessions/{session}/screenshot"),
    ] {
        let (status, _, _) = fleet.http(
            "GET",
            &path,
            &[("authorization", &format!("Bearer {other}"))],
            Value::Null,
        );
        assert_eq!(status, 404, "ungranted token knew the session ID");
    }
    let mut agent = Worker(
        machine
            .fleet(&["mcp", "--hub", &fleet.origin(), "--allow-devices"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut input = agent.0.stdin.take().unwrap();
    let output = agent.0.stdout.take().unwrap();
    let (send, recv) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let ask = |input: &mut std::process::ChildStdin, id: u32, method: &str, params: Value| {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        loop {
            let line = recv.recv_timeout(Duration::from_secs(20)).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["id"] == id {
                assert!(
                    reply["error"].is_null() && reply["result"]["isError"] != true,
                    "{reply}"
                );
                break reply["result"].clone();
            }
        }
    };
    ask(
        &mut input,
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    let mut call = |id, name: &str, args: Value| {
        ask(
            &mut input,
            id,
            "tools/call",
            json!({"name":name,"arguments":args}),
        )
    };
    call(
        2,
        "connect_device",
        json!({"sessionId":session,"revision":revision}),
    );
    call(3, "tap", json!({"sessionId":session,"identifier":"button"}));
    let tree = call(4, "query_ui_tree", json!({"sessionId":session}));
    assert!(tree.to_string().contains("Done"), "{tree}");
    call(5, "disconnect_device", json!({"sessionId":session}));
    drop(input);
    wait_until(Duration::from_secs(20), "MCP and worker exit", || {
        agent.0.try_wait().unwrap().is_some() && worker.0.try_wait().unwrap().is_some()
    });
    assert!(agent.0.wait().unwrap().success());
    assert!(worker.0.wait().unwrap().success());
    assert!(!machine.root.path().join("pool/1/.tether-occupied").exists());
}
