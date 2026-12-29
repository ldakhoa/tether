//! The offline examples never read a workers file or contact a service manager.
use serde_json::Value;
use std::process::Command;

#[test]
fn mac_availability_requires_explicit_examples_and_cannot_change_a_service() {
    let home = tempfile::tempdir().unwrap();
    let run = |words: &str, status| {
        let output = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
            .env_clear()
            .env("HOME", home.path())
            .current_dir(home.path())
            .arg("service")
            .args(words.split_whitespace())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(status), "{words}");
        if status == 0 {
            assert!(output.stderr.is_empty());
            String::from_utf8(output.stdout).unwrap()
        } else {
            assert!(output.stdout.is_empty());
            String::from_utf8(output.stderr).unwrap()
        }
    };
    assert!(run("--help", 0).contains("availability --example"));
    let text = run("availability --example", 0);
    assert!(text.contains("examples only") && text.contains("Rollback"));
    let result: Value = serde_json::from_str(&run("availability --example --json", 0)).unwrap();
    assert_eq!(result["example"], true);
    assert_eq!(result["preLoginSupported"], false);
    assert_eq!(result["default"], "login");
    let rows = result["scenarios"].as_array().unwrap();
    let row = |name: &str| rows.iter().find(|row| row["id"] == name).unwrap();
    assert_eq!(row("unlocked")["worker"], "login_required");
    assert_eq!(row("pre_login_trial")["workerOwner"], Value::Null);
    assert_eq!(row("conflict")["workerOwner"], Value::Null);
    assert_eq!(row("login")["workerOwner"], "login");
    assert_eq!(row("no_approval")["hub"], "available");
    assert_eq!(row("no_approval")["worker"], "unavailable");
    for row in rows {
        for key in ["next", "rollback"] {
            assert!(!row[key].as_str().unwrap().is_empty());
        }
    }
    for words in [
        "availability",
        "availability --json",
        "availability --example restart",
        "availability --example --system",
        "availability --example workers.json",
        "availability --example --fix",
        "availability --example --ready",
    ] {
        assert!(run(words, 2).contains("availability --example"));
    }
    assert_eq!(home.path().read_dir().unwrap().count(), 0);
}
