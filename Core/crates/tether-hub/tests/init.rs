//! `tether-hub init` as a program without a terminal: what it needs, what it writes, and that a
//! hub then starts from it.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const PASSWORD: &str = "a password of tests";

fn hub(home: &Path, words: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tether-hub"))
        .args(words)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn it_needs_its_options_without_a_terminal_and_leaves_a_hub_that_passes_its_checks() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join(".local/state/tether-hub");

    let ran = hub(home.path(), &["init"]);
    assert_eq!(ran.status.code(), Some(2));
    let error = text(&ran.stderr);
    for option in ["--admin-email", "--admin-password-file", "--yes"] {
        assert!(error.contains(option), "{error}");
    }
    assert!(!state.exists());

    // There is no option for the password itself.
    let ran = hub(home.path(), &["init", "--admin-password", PASSWORD]);
    assert_eq!(ran.status.code(), Some(2));
    assert!(!text(&ran.stderr).contains(PASSWORD));

    let file = home.path().join("password");
    std::fs::write(&file, format!("{PASSWORD}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let words = [
        "init",
        "--admin-email",
        "ana@example.com",
        "--admin-password-file",
        file.to_str().unwrap(),
        "--public-origin",
        "https://fleet.example.com",
        "--listen",
        "127.0.0.1:0",
        "--yes",
    ];
    let ran = hub(home.path(), &words);
    let out = text(&ran.stdout);
    assert!(ran.status.success(), "{out}{}", text(&ran.stderr));
    // The default folder needs no option in what comes next.
    assert!(out.contains("tether-hub serve\n"), "{out}");
    assert!(out.contains("tether-hub host add <name>\n"), "{out}");
    assert!(!out.contains(PASSWORD));
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&state), 0o700);
    assert_eq!(mode(&state.join("settings.json")), 0o600);

    let checked = hub(home.path(), &["config", "check"]);
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    let origin = hub(home.path(), &["config", "get", "public-origin"]);
    assert!(text(&origin.stdout).contains("https://fleet.example.com"));
    // The link of a new Mac names the address already, before the hub has run.
    let added = hub(home.path(), &["host", "add", "Studio"]);
    assert!(
        text(&added.stdout).contains("https://fleet.example.com"),
        "{}",
        text(&added.stdout)
    );

    let again = hub(home.path(), &words);
    assert_eq!(again.status.code(), Some(1));
    assert!(text(&again.stderr).contains("set up already"));
}
