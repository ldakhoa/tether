//! The SSH tunnel through the real `tether-hub` program, with a fake `ssh`: the offline check,
//! status, and `ssh` ending with a hub that is killed.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const ORIGIN: &str = "https://127.0.0.1:9";

struct Setup {
    dir: tempfile::TempDir,
}

impl Setup {
    fn new() -> Self {
        // Short, for the hub's sockets.
        let dir = tempfile::Builder::new()
            .prefix("hub-tunnel-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = dir.path().display().to_string();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let write = |path: PathBuf, text: String, mode: u32| {
            fs::write(&path, text).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        };
        // Made by `cp`, because Linux refuses to run a file that is open for writing, and a program
        // another test starts meanwhile would inherit it open from this process.
        let script = |name: &str, text: String| {
            let draft = bin.join(format!("{name}.draft"));
            write(draft.clone(), text, 0o755);
            let copied = Command::new("cp")
                .arg("-p")
                .args([&draft, &bin.join(name)])
                .status()
                .unwrap();
            assert!(copied.success());
        };
        script(
            "ssh",
            format!(
                r#"#!/bin/sh
if [ "$1" = "-G" ]; then
    printf 'identityfile {root}/id\nuserknownhostsfile {root}/known\nbatchmode yes\nidentitiesonly yes\nexitonforwardfailure yes\nstricthostkeychecking true\nglobalknownhostsfile /dev/null\nforwardagent no\npermitlocalcommand no\nclearallforwardings no\nremoteforward [127.0.0.1]:39002 ./hub.sock\n'
    exit 0
fi
echo $$ >> '{root}/pids'
exec sleep 600
"#
            ),
        );
        script("ssh-keygen", "#!/bin/sh\nexit 0\n".into());
        write(dir.path().join("id"), "key\n".into(), 0o600);
        write(
            dir.path().join("known"),
            "[192.0.2.4]:22 ssh-ed25519 AAAA\n".into(),
            0o644,
        );
        let setup = Self { dir };
        setup.settings(json!({}));
        setup
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn settings(&self, extra: Value) -> PathBuf {
        let mut value = json!({
            "host": "192.0.2.4",
            "user": "tether-tunnel",
            "identity_file": self.path("id"),
            "known_hosts_file": self.path("known"),
            "remote_port": 39002,
            "ssh": self.path("bin/ssh"),
        });
        for (key, item) in extra.as_object().unwrap() {
            value[key] = item.clone();
        }
        let path = self.path("tunnel.json");
        fs::write(&path, value.to_string()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    fn state(&self) -> PathBuf {
        let state = self.path("state");
        if !state.exists() {
            fs::create_dir(&state).unwrap();
            fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        }
        state
    }

    fn hub(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tether-hub"));
        command.env_clear().arg("--state-dir").arg(self.state());
        command
    }

    fn check(&self, json: bool) -> (bool, String, String) {
        let mut command = self.hub();
        command
            .args(["access", "tunnel-check"])
            .arg(self.path("tunnel.json"))
            .args(["--public-origin", ORIGIN]);
        if json {
            command.arg("--json");
        }
        let output = command.output().unwrap();
        let (out, error) = (
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        );
        // Nothing the operator's files hold or where they are.
        for text in [&out, &error] {
            assert!(
                !text.contains(&*self.dir.path().to_string_lossy()),
                "{text}"
            );
        }
        (output.status.success(), out, error)
    }

    fn pids(&self) -> Vec<i32> {
        fs::read_to_string(self.path("pids"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.parse().ok())
            .collect()
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: kill with signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn tunnel_check_says_it_made_no_connection_and_refuses_bad_settings() {
    let setup = Setup::new();
    let (ok, out, error) = setup.check(false);
    assert!(ok, "{out}{error}");
    assert_eq!(
        out,
        "The tunnel settings are ready for 192.0.2.4:22, forwarding its 127.0.0.1:39002 to this hub. No connection was made.\n"
    );
    let (ok, out, _) = setup.check(true);
    assert!(ok);
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        value,
        json!({"server": "192.0.2.4:22", "remote_port": 39002, "ready": true, "offline": true})
    );
    assert!(setup.pids().is_empty(), "ssh connected");
    setup.settings(json!({"host": "-oProxyCommand=touch /tmp/x"}));
    let (ok, out, error) = setup.check(false);
    assert!(!ok);
    assert_eq!(out, "");
    assert!(error.contains("plain host name"), "{error}");
    setup.settings(json!({"proxy": "socks"}));
    let (ok, _, error) = setup.check(false);
    assert!(!ok);
    assert!(error.contains("tunnel settings file"), "{error}");
}

#[test]
fn serve_refuses_a_tunnel_without_an_https_origin() {
    let setup = Setup::new();
    let output = setup
        .hub()
        .args(["serve", "--listen", &free_port().to_string(), "--tunnel"])
        .arg(setup.path("tunnel.json"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("--public-origin https://"), "{error}");
}

/// The hub reports its tunnel in status, and ssh ends with the hub even when the hub is killed
/// and has no chance to stop it.
#[test]
fn ssh_ends_with_a_killed_hub() {
    let setup = Setup::new();
    let mut hub = setup
        .hub()
        .args(["serve", "--listen", &free_port().to_string()])
        .args(["--public-origin", ORIGIN, "--tunnel"])
        .arg(setup.path("tunnel.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("ssh", || !setup.pids().is_empty());
    let status = || {
        let output = setup.hub().args(["status", "--json"]).output().unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap_or_default()
    };
    wait_for("status", || {
        status()["hub"]["tunnel"]["problem"].is_string()
    });
    let tunnel = status()["hub"]["tunnel"].clone();
    assert_eq!(tunnel["server"], "192.0.2.4:22");
    assert_eq!(tunnel["remote_port"], 39002);
    assert_eq!(tunnel["state"], "starting");
    let text = setup.hub().arg("status").output().unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(
        text.contains("The tunnel through 192.0.2.4:22 is starting, since just now. The public address does not reach the tunnel."),
        "{text}"
    );
    let pid = setup.pids()[0];
    assert!(alive(pid));
    hub.kill().unwrap();
    hub.wait().unwrap();
    wait_for("ssh to end", || !alive(pid));
    // The folder the killed hub left goes when the hub starts again.
    let left = |state: &Path| {
        fs::read_dir(state)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("tunnel-"))
            .count()
    };
    assert_eq!(left(&setup.state()), 1);
    let mut again = setup
        .hub()
        .args(["serve", "--listen", &free_port().to_string()])
        .args(["--public-origin", ORIGIN, "--tunnel"])
        .arg(setup.path("tunnel.json"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_for("ssh again", || setup.pids().len() == 2);
    assert_eq!(left(&setup.state()), 1);
    let second = setup.pids()[1];
    // A hub that is told to stop ends ssh and removes its folder.
    // SAFETY: kill has no memory preconditions; the pid is the hub this test started.
    unsafe {
        libc::kill(i32::try_from(again.id()).unwrap(), libc::SIGTERM);
    }
    again.wait().unwrap();
    wait_for("ssh to end", || !alive(second));
    assert_eq!(left(&setup.state()), 0);
}
