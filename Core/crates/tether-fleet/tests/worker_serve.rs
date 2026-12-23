//! `tether-fleet worker serve` and the supervisor that starts it, as programs: what they say
//! before there is a device. The lives of a worker are tested beside its code.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};

const SIMULATOR: &str =
    "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3";

fn tether_fleet(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .env("HOME", home)
        .env("TETHER_FLEET_TEST_PRESSURE", "1")
        .args(args)
        .output()
        .unwrap()
}

/// The one event a worker that could not begin writes.
fn event(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let event = serde_json::from_str(lines.next().unwrap_or_default())
        .unwrap_or_else(|_| panic!("no event in {text:?}"));
    assert_eq!(lines.next(), None, "{text}");
    event
}

#[test]
fn a_worker_that_cannot_begin_says_why_as_an_event() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("daemon");
    let pool = home.path().join("pool");
    let worker = |more: &[&str]| {
        let mut args = vec!["worker", "serve", "--json", "--hub", "http://127.0.0.1:9"];
        args.extend(["--state-dir", state.to_str().unwrap()]);
        args.extend(["--fleet-worker-pool", pool.to_str().unwrap()]);
        args.extend(["--fleet-baseline", "pixel@1"]);
        args.extend(more);
        tether_fleet(home.path(), &args)
    };
    let refused = worker(&["--fleet-worker-warm"]);
    assert_eq!(refused.status.code(), Some(2));
    let said = event(&refused);
    assert_eq!(said["event"], "error");
    assert!(
        said["message"]
            .as_str()
            .unwrap()
            .contains("--fleet-worker-idle"),
        "{said}"
    );

    let refused = worker(&[]);
    assert_eq!(refused.status.code(), Some(1));
    let said = event(&refused);
    assert_eq!(said["event"], "error");
    assert!(
        said["message"]
            .as_str()
            .unwrap()
            .contains("TETHER_HUB_TOKEN"),
        "{said}"
    );
    assert!(!state.exists(), "nothing was made for it");
}

#[test]
fn a_supervisor_without_a_mac_refuses_a_simulator_before_it_starts_anything() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().canonicalize().unwrap();
    let pool = root.join("pool");
    let file = root.join("workers.json");
    let body = json!({"version": 1, "hub": "http://127.0.0.1:9", "pool": pool,
        "state": root.join("state"), "tokens": root.join("tokens"),
        "daemon": env!("CARGO_BIN_EXE_tether-fleet"), "limits": {"total": 1},
        "targets": [{"baseline": "phone@1", "ready": 1}]});
    fs::write(&file, body.to_string()).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let file = file.to_str().unwrap();
    let text = |output: &Output| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };

    let done = tether_fleet(&root, &["worker", "setup", file]);
    assert!(done.status.success(), "{}", text(&done));
    let pool = pool.to_str().unwrap();
    let done = tether_fleet(
        &root,
        &["baseline", "create", pool, "phone@1", "--ios", SIMULATOR],
    );
    assert!(done.status.success(), "{}", text(&done));

    let checked = tether_fleet(&root, &["worker", "check", file, "--json"]);
    assert_eq!(checked.status.code(), Some(1), "{}", text(&checked));
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["worker"]["program"], "tether-fleet");
    assert_eq!(report["worker"]["arguments"][0], "worker");
    let problems = report["problems"].as_array().unwrap();
    assert!(
        problems
            .iter()
            .any(|one| one.as_str().unwrap().contains("need a Mac")),
        "{report}"
    );

    let refused = tether_fleet(&root, &["worker", "run", file]);
    assert!(!refused.status.success());
    assert!(text(&refused).contains("need a Mac"), "{}", text(&refused));
}
