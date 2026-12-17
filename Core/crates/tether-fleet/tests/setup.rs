#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs::{self, File, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags, fcntl_getfl, fcntl_setfl, open};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

const SDKMANAGER: &str = r#"#!/bin/sh
set -eu
test "$1" = "--sdk_root=$ANDROID_HOME"
test "$2" = platform-tools
test "$#" = 2
test -z "${TETHER_HUB_API_TOKEN:-}${TETHER_HUB_RUN_TOKEN:-}${TETHER_AUTH_TOKEN:-}"
mkdir -p "$ANDROID_HOME/platform-tools"
touch "$ANDROID_HOME/platform-tools/adb"
chmod 700 "$ANDROID_HOME/platform-tools/adb"
"#;

const AVDMANAGER: &str = r#"#!/bin/sh
set -eu
test "$1 $2 $3" = 'create avd --name'
test "$5" = '--package'
test "$7" = '--device'
test "$9" = '--path'
test "$#" = 10
test "${10}" = "$ANDROID_AVD_HOME/$4.avd"
test ! -e "$ANDROID_AVD_HOME/$4.ini"
test -z "${TETHER_HUB_API_TOKEN:-}${TETHER_HUB_RUN_TOKEN:-}${TETHER_AUTH_TOKEN:-}"
mkdir -p "${10}"
touch "${10}/config.ini"
printf 'path=%s\n' "${10}" > "$ANDROID_AVD_HOME/$4.ini"
"#;

fn fixture(root: &Path) -> Command {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64-v8a",
        _ => "x86_64",
    };
    for (name, contents) in [
        ("jdk/bin/java", ""),
        ("jdk/bin/javac", ""),
        ("SDK tools/emulator/emulator", ""),
        ("SDK tools/build-tools/35.0.0/aapt", ""),
        ("SDK tools/cmdline-tools/latest/bin/sdkmanager", SDKMANAGER),
        ("SDK tools/cmdline-tools/latest/bin/avdmanager", AVDMANAGER),
        (
            &format!("SDK tools/system-images/android-35/google_apis/{arch}/system.img"),
            "",
        ),
    ] {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, contents).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o700)).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
    command
        .env_clear()
        .current_dir(root)
        .env("HOME", root)
        .env("SHELL", "/bin/zsh")
        .env("JAVA_HOME", root.join("jdk"))
        .env("ANDROID_SDK_ROOT", root.join("SDK tools"))
        .env("ANDROID_AVD_HOME", root.join("avds"))
        .env("TETHER_HUB_API_TOKEN", "private-token")
        .env("TETHER_HUB_RUN_TOKEN", "private-token")
        .env("TETHER_AUTH_TOKEN", "private-token")
        .args(["setup", "android"]);
    command
}

fn terminal() -> (File, File) {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let name = ptsname(&master, Vec::new()).unwrap();
    let slave = open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    fcntl_setfl(&master, fcntl_getfl(&master).unwrap() | OFlags::NONBLOCK).unwrap();
    (master.into(), slave.into())
}

fn interact(mut command: Command, answers: &[(&str, &str)], expected: i32) -> String {
    let (mut master, slave) = terminal();
    let mut child = command
        .stdin(slave.try_clone().unwrap())
        .stdout(slave.try_clone().unwrap())
        .stderr(slave)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let mut log = String::new();
    let mut cursor = 0;
    let mut answered = 0;
    loop {
        let mut bytes = [0; 4096];
        match master.read(&mut bytes) {
            Ok(count) if count > 0 => log.push_str(&String::from_utf8_lossy(&bytes[..count])),
            Err(error)
                if error.kind() != ErrorKind::WouldBlock
                    && error.raw_os_error() != Some(rustix::io::Errno::IO.raw_os_error()) =>
            {
                panic!("{error}")
            }
            _ => {
                if let Some(status) = child.try_wait().unwrap() {
                    assert_eq!(status.code(), Some(expected), "{log}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if log[cursor..].contains("[y/N] ") {
            let Some((pattern, answer)) = answers.get(answered) else {
                let _ = child.kill();
                let _ = child.wait();
                panic!("unexpected confirmation: {log}");
            };
            if !log[cursor..].contains(pattern) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("unexpected command: {log}");
            }
            answered += 1;
            cursor = log.len();
            writeln!(master, "{answer}").unwrap();
        }
        if start.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("setup timed out: {log}");
        }
    }
    assert_eq!(answered, answers.len(), "{log}");
    assert!(!log.contains("private-token"));
    log
}

#[test]
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn attended_setup_confirms_each_change_then_rechecks_without_booting() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let command = fixture(root);
    let log = interact(
        command,
        &[
            ("SDK tools/cmdline-tools/latest/bin/sdkmanager", "yes"),
            (".zshrc", "Y"),
            ("Use avdmanager", "yes"),
        ],
        0,
    );
    assert!(log.contains("SETUP COMPLETE"));
    assert!(
        fs::read_to_string(root.join(".zshrc"))
            .unwrap()
            .contains("SDK tools")
    );
    assert_eq!(fs::read_dir(root.join("avds")).unwrap().count(), 8);
    let log = interact(fixture(root), &[(".zshrc", "n")], 0);
    assert!(!log.contains("Use avdmanager"));
}

#[test]
fn declining_or_running_in_ci_cannot_install_even_with_a_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let log = interact(
        fixture(root),
        &[("SDK tools/cmdline-tools/latest/bin/sdkmanager", "")],
        1,
    );
    assert!(log.contains("SETUP INCOMPLETE"));
    let mut command = fixture(root);
    command.env("CI", "true");
    assert!(interact(command, &[], 1).contains("Read-only setup"));
    for input_only in [false, true] {
        let (mut master, slave) = terminal();
        let mut command = fixture(root);
        if input_only {
            writeln!(master, "no").unwrap();
            command.stdin(slave);
        } else {
            command.stdout(slave).stdin(Stdio::null());
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        if input_only {
            assert!(String::from_utf8_lossy(&output.stdout).contains("Read-only setup"));
        }
    }
    assert!(!root.join(".zshrc").exists());
    assert!(!root.join("avds").exists());
    assert!(!root.join("SDK tools/platform-tools").exists());
}
