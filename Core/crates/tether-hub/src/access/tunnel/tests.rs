use super::*;
use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex as StdMutex;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixStream};
use tokio_rustls::TlsAcceptor;

use crate::access::fake::write_program;
use crate::{Hub, HubConfig};

const HOST: &str = "fleet.example.test";
const PUBLIC: &str = "https://fleet.example.test";

fn write(dir: &Path, name: &str, bytes: impl AsRef<[u8]>, mode: u32) -> PathBuf {
    let file = dir.join(name);
    fs::write(&file, bytes).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    file
}

/// A private folder with a short path, for the hub's sockets.
fn folder() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("hub-tunnel-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

/// A fake `ssh` and `ssh-keygen` that do what the file `mode` beside them says, and note how
/// they were run. Its `-G` answers as OpenSSH does.
fn fake_ssh(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir(&bin).unwrap();
    let root = dir.display();
    write_program(
        &bin.join("ssh"),
        format!(
            r#"#!/bin/sh
root='{root}'
if [ "$1" = "-G" ]; then
    printf 'identityfile {root}/id_tunnel\nuserknownhostsfile {root}/known hosts\nbatchmode yes\nidentitiesonly yes\nexitonforwardfailure yes\nstricthostkeychecking true\nglobalknownhostsfile /dev/null\nforwardagent no\npermitlocalcommand no\nclearallforwardings no\nremoteforward [127.0.0.1]:39002 ./hub.sock\n'
    exit 0
fi
printf '%s\n' "$@" > "$root/args"
pwd > "$root/cwd"
env | sort > "$root/env"
echo $$ >> "$root/pids"
case "$(cat "$root/mode")" in
    key) echo 'someone@192.0.2.4: Permission denied (publickey).' >&2; exit 255 ;;
    port) echo 'Error: remote port forwarding failed for listen port 39002' >&2; exit 255 ;;
    unreachable) sleep 0.4; echo 'ssh: connect to host 192.0.2.4 port 2222: Operation timed out' >&2; exit 255 ;;
    changed) printf '@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed.\n' >&2; exit 255 ;;
    *) echo $$ > "$root/connected"; echo 'Authenticated to 192.0.2.4.' >&2; exec sleep 600 ;;
esac
"#
        ),
        0o755,
    );
    write_program(
        &bin.join("ssh-keygen"),
        format!("#!/bin/sh\nexit \"$(cat '{root}/keygen' 2>/dev/null || echo 0)\"\n"),
        0o755,
    );
    fs::write(dir.join("mode"), "run").unwrap();
    bin.join("ssh")
}

struct Files {
    dir: tempfile::TempDir,
    ssh: PathBuf,
    key: PathBuf,
    known: PathBuf,
}

impl Files {
    fn new() -> Self {
        let dir = folder();
        let ssh = fake_ssh(dir.path());
        let key = write(dir.path(), "id_tunnel", "not a real key\n", 0o600);
        let known = write(
            dir.path(),
            "known hosts",
            "[192.0.2.4]:2222 ssh-ed25519 AAAA\n",
            0o644,
        );
        Self {
            dir,
            ssh,
            key,
            known,
        }
    }

    fn settings(&self, extra: serde_json::Value) -> PathBuf {
        let mut value = json!({
            "host": "192.0.2.4",
            "port": 2222,
            "user": "tether-tunnel",
            "identity_file": self.key,
            "known_hosts_file": self.known,
            "remote_port": 39002,
            "ssh": self.ssh,
        });
        for (key, item) in extra.as_object().unwrap() {
            if item.is_null() {
                value.as_object_mut().unwrap().remove(key);
            } else {
                value[key] = item.clone();
            }
        }
        write(self.dir.path(), "tunnel.json", value.to_string(), 0o600)
    }

    fn read(&self, extra: serde_json::Value) -> Result<Tunnel, &'static str> {
        Tunnel::read(&self.settings(extra), Origin::parse(PUBLIC).unwrap())
    }

    fn mode(&self, mode: &str) {
        fs::write(self.dir.path().join("mode"), mode).unwrap();
    }

    fn noted(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }
}

#[test]
fn preflight_measures_the_tunnel_socket_in_bytes_without_creating_state() {
    let files = Files::new();
    let config = files.settings(json!({}));
    let check = |folder: &Path| {
        check_files(
            &Settings::for_folder(folder)
                .with_option("public-origin", PUBLIC)
                .with_option("tunnel", config.to_str().unwrap()),
        )
    };
    // Include both separators, the six random characters and the socket name.
    let parent = files.dir.path();
    let room = MAX_SOCKET_PATH - parent.join("x/tunnel-XXXXXX/hub.sock").as_os_str().len();
    let short = parent.join(format!("{}x", "s".repeat(room)));
    let long = parent.join(format!("{}é", "s".repeat(room)));
    check(&short).unwrap();
    check_files(&Settings::for_folder(&long)).unwrap();
    assert_eq!(check(&long).unwrap_err(), SOCKET_PATH);
    assert!(!short.exists() && !long.exists());
}

#[test]
fn refuses_settings_ssh_could_read_as_options_or_tokens() {
    let files = Files::new();
    assert!(files.read(json!({})).is_ok());
    for (extra, problem) in [
        (json!({"host": "-oProxyCommand=sh"}), NAMES),
        (json!({"host": "hub host"}), NAMES),
        (json!({"host": "hub;sh"}), NAMES),
        (json!({"host": ""}), NAMES),
        (json!({"host": "edge.example.com:22"}), NAMES),
        (json!({"host": "[2001:db8::4]"}), NAMES),
        (json!({"user": "-x"}), NAMES),
        (json!({"user": "someone@192.0.2.4"}), NAMES),
        (json!({"user": "a b"}), NAMES),
        (json!({"port": 0}), PORTS),
        (json!({"remote_port": 0}), PORTS),
        (json!({"remote_port": 70000}), CONFIG),
        (json!({"bind": "0.0.0.0"}), CONFIG),
        (json!({"remote_port": null}), CONFIG),
        (json!({"identity_file": "id_tunnel"}), PATHS),
        (json!({"identity_file": "/tmp/%d/id"}), PATHS),
        (json!({"known_hosts_file": "/tmp/$HOME/known"}), PATHS),
        (json!({"known_hosts_file": "/tmp/\"known"}), PATHS),
        (json!({"ca_file": "/tmp/a\\b"}), PATHS),
        (json!({"ssh": "/tmp/ssh\n"}), PATHS),
        (json!({"ssh": "/etc/hosts"}), SSH),
        (json!({"known_hosts_file": "/nonexistent/known"}), KNOWN),
        (json!({"ca_file": files.key}), CA),
    ] {
        assert_eq!(files.read(extra.clone()).err(), Some(problem), "{extra}");
    }
    // The key must be private, the known hosts file not empty or open to others' changes.
    fs::set_permissions(&files.key, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(files.read(json!({})).err(), Some(KEY));
    fs::set_permissions(&files.key, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&files.known, "\n").unwrap();
    assert_eq!(files.read(json!({})).err(), Some(KNOWN));
    fs::write(&files.known, "[192.0.2.4]:2222 ssh-ed25519 AAAA\n").unwrap();
    fs::set_permissions(&files.known, fs::Permissions::from_mode(0o666)).unwrap();
    assert_eq!(files.read(json!({})).err(), Some(KNOWN));
    fs::set_permissions(&files.known, fs::Permissions::from_mode(0o644)).unwrap();
    // The settings file itself: private, small and nothing but settings.
    let path = files.settings(json!({}));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        Tunnel::read(&path, Origin::parse(PUBLIC).unwrap()).err(),
        Some(CONFIG)
    );
    let large = write(files.dir.path(), "large.json", " ".repeat(17 * 1024), 0o600);
    assert_eq!(
        Tunnel::read(&large, Origin::parse(PUBLIC).unwrap()).err(),
        Some(CONFIG)
    );
    // Only for an HTTPS public origin.
    assert_eq!(
        Tunnel::read(
            &files.settings(json!({})),
            Origin::parse("http://localhost:48640").unwrap()
        )
        .err(),
        Some(ORIGIN)
    );
}

#[test]
fn runs_ssh_with_exactly_these_arguments() {
    let files = Files::new();
    let tunnel = files.read(json!({})).unwrap();
    let arguments: Vec<String> = tunnel
        .arguments()
        .into_iter()
        .map(|a| a.into_string().unwrap())
        .collect();
    let mut expected = vec![
        "-F",
        "none",
        "-N",
        "-T",
        "-l",
        "tether-tunnel",
        "-p",
        "2222",
    ];
    for option in SSH_OPTIONS {
        expected.extend(["-o", option]);
    }
    let key = format!("IdentityFile=\"{}\"", files.key.display());
    let known = format!("UserKnownHostsFile=\"{}\"", files.known.display());
    expected.extend([
        "-o",
        &key,
        "-o",
        &known,
        "-R",
        "127.0.0.1:39002:./hub.sock",
        "192.0.2.4",
    ]);
    assert_eq!(arguments, expected);
    assert!(
        !SSH_OPTIONS
            .iter()
            .any(|o| o.contains("ClearAllForwardings"))
    );
    assert_eq!(tunnel.server(), "192.0.2.4:2222");
    let six = files.read(json!({"host": "2001:db8::4"})).unwrap();
    assert_eq!(six.server(), "[2001:db8::4]:2222");
    assert_eq!(files.read(json!({"port": null})).unwrap().port, 22);
}

#[tokio::test]
async fn checks_the_key_and_the_ssh_options_offline() {
    let files = Files::new();
    let tunnel = files.read(json!({})).unwrap();
    let work = folder();
    assert_eq!(tunnel.verify(work.path()).await, Ok(()));
    fs::write(files.dir.path().join("keygen"), "1").unwrap();
    assert_eq!(tunnel.verify(work.path()).await, Err(ENCRYPTED));
    fs::write(files.dir.path().join("keygen"), "0").unwrap();
    // A forward this ssh would not set up as asked.
    let other = files.read(json!({"remote_port": 39003})).unwrap();
    assert_eq!(other.verify(work.path()).await, Err(OPTIONS));
    // ssh never ran for real: -G and ssh-keygen only.
    assert_eq!(files.noted("args"), "");
}

/// The real OpenSSH client reads the arguments as meant, and the real ssh-keygen tells a key with
/// a passphrase from one without. Neither connects anywhere.
#[tokio::test]
async fn the_system_ssh_takes_the_arguments_and_refuses_an_encrypted_key() {
    if !Path::new(DEFAULT_SSH).exists() || !Path::new("/usr/bin/ssh-keygen").exists() {
        return;
    }
    let files = Files::new();
    let generate = |name: &str, passphrase: &str| {
        let key = files.dir.path().join(name);
        let status = std::process::Command::new("/usr/bin/ssh-keygen")
            .args([
                "-q", "-t", "ed25519", "-C", "tunnel", "-N", passphrase, "-f",
            ])
            .arg(&key)
            .status()
            .unwrap();
        assert!(status.success());
        key
    };
    let plain = generate("plain", "");
    let locked = generate("locked", "a passphrase");
    let work = folder();
    let tunnel = files
        .read(json!({"ssh": DEFAULT_SSH, "identity_file": plain}))
        .unwrap();
    assert_eq!(tunnel.verify(work.path()).await, Ok(()));
    // Names ssh would split, cut short or unquote are read as written.
    let odd = files.dir.path().join("someone's 'own' #1");
    fs::create_dir(&odd).unwrap();
    let key = write(&odd, "id", fs::read(&plain).unwrap(), 0o600);
    let known = write(&odd, "known", fs::read(&files.known).unwrap(), 0o644);
    let tunnel = files
        .read(json!({"ssh": DEFAULT_SSH, "identity_file": key, "known_hosts_file": known}))
        .unwrap();
    assert_eq!(tunnel.verify(work.path()).await, Ok(()));
    // Without its key file, ssh offers no other key of this account.
    fs::remove_file(&key).unwrap();
    let output = tunnel
        .command(&tunnel.ssh, work.path())
        .arg("-G")
        .args(tunnel.arguments())
        .stdout(Stdio::piped())
        .output()
        .await
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let offered: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("identityfile "))
        .collect();
    assert_eq!(offered, [format!("identityfile {}", key.display())]);
    let tunnel = files
        .read(json!({"ssh": DEFAULT_SSH, "identity_file": locked}))
        .unwrap();
    assert_eq!(tunnel.verify(work.path()).await, Err(ENCRYPTED));
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Edge {
    /// Passes the connection on to the hub's tunnel socket.
    Forward,
    /// Answers like a hub, but not this one.
    OtherHub,
    /// Answers 502, like a proxy with nothing behind it.
    Broken,
    /// Presents a certificate for another name.
    WrongName,
    /// Passes the connection on to the hub's own HTTP listener, as a local DNS record would.
    Direct,
    /// Answers 502 once, like a proxy reloading, then forwards again.
    BrokenOnce,
    /// Asks the hub through the tunnel but answers 502 itself.
    AnswerLost,
}

const BAD_GATEWAY: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";

/// The HTTPS proxy on the tunnel's server, played on loopback.
struct FakeEdge {
    address: SocketAddr,
    mode: Arc<StdMutex<Edge>>,
    /// The hub's HTTP listener, for [`Edge::Direct`].
    hub: Arc<StdMutex<Option<SocketAddr>>>,
    ca: Vec<u8>,
}

/// A certificate for `host` from `ca`, served.
fn acceptor(host: &str, ca: &rcgen::Issuer<'_, rcgen::KeyPair>) -> TlsAcceptor {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec![host.into()])
        .unwrap()
        .signed_by(&key, ca)
        .unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )
    .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

fn socket_in(state: &Path) -> Option<PathBuf> {
    fs::read_dir(state)
        .ok()?
        .flatten()
        .find(|entry| entry.file_name().to_string_lossy().starts_with(FOLDER))
        .map(|entry| entry.path().join(SOCKET))
}

impl FakeEdge {
    async fn start(state: PathBuf) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let root = params.self_signed(&key).unwrap();
        let ca = root.pem().into_bytes();
        let issuer = rcgen::Issuer::new(params, key);
        let right = acceptor(HOST, &issuer);
        let wrong = acceptor("other.example.test", &issuer);
        let mode = Arc::new(StdMutex::new(Edge::Forward));
        let current = mode.clone();
        let hub = Arc::new(StdMutex::new(None));
        let hub_address = hub.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let mode = {
                    let mut current = current.lock().unwrap();
                    let mode = *current;
                    if mode == Edge::BrokenOnce {
                        *current = Edge::Forward;
                    }
                    mode
                };
                let acceptor = if mode == Edge::WrongName {
                    wrong.clone()
                } else {
                    right.clone()
                };
                let state = state.clone();
                let hub_address = *hub_address.lock().unwrap();
                tokio::spawn(async move {
                    let Ok(mut secure) = acceptor.accept(stream).await else {
                        return;
                    };
                    let answer: &[u8] = match mode {
                        Edge::Forward => {
                            let Some(path) = socket_in(&state) else {
                                return;
                            };
                            let Ok(mut hub) = UnixStream::connect(path).await else {
                                return;
                            };
                            let _ = tokio::io::copy_bidirectional(&mut secure, &mut hub).await;
                            return;
                        }
                        Edge::Direct => {
                            let Some(address) = hub_address else {
                                return;
                            };
                            let Ok(mut hub) = TcpStream::connect(address).await else {
                                return;
                            };
                            let _ = tokio::io::copy_bidirectional(&mut secure, &mut hub).await;
                            return;
                        }
                        Edge::AnswerLost => {
                            let mut head = vec![0u8; 2048];
                            let read = secure.read(&mut head).await.unwrap_or(0);
                            if let Some(path) = socket_in(&state)
                                && let Ok(mut hub) = UnixStream::connect(path).await
                            {
                                let _ = hub.write_all(&head[..read]).await;
                                let _ = hub.read(&mut head).await;
                            }
                            let _ = secure.write_all(BAD_GATEWAY).await;
                            let _ = secure.shutdown().await;
                            return;
                        }
                        Edge::OtherHub => b"HTTP/1.1 200 OK\r\nx-tether-hub: ok\r\ncontent-length: 3\r\nconnection: close\r\n\r\nok\n",
                        Edge::Broken | Edge::BrokenOnce | Edge::WrongName => BAD_GATEWAY,
                    };
                    let mut head = [0u8; 2048];
                    let _ = secure.read(&mut head).await;
                    let _ = secure.write_all(answer).await;
                    let _ = secure.shutdown().await;
                });
            }
        });
        Self {
            address,
            mode,
            hub,
            ca,
        }
    }

    fn set(&self, mode: Edge) {
        *self.mode.lock().unwrap() = mode;
    }
}

const FAST: Timing = Timing {
    first_probe: Duration::from_millis(50),
    retry: Duration::from_millis(100),
    steady: Duration::from_millis(300),
    min_backoff: Duration::from_millis(50),
    max_backoff: Duration::from_millis(200),
    probe: Duration::from_secs(5),
    settled: Duration::ZERO,
};

struct Running {
    files: Files,
    state: tempfile::TempDir,
    edge: FakeEdge,
    hub: Hub,
}

impl Running {
    async fn start(limit: usize) -> Self {
        Self::start_with(limit, |_, _| {}).await
    }

    /// Starts a hub whose tunnel `change` adjusts first.
    async fn start_with(limit: usize, change: impl FnOnce(&mut Tunnel, &FakeEdge)) -> Self {
        let files = Files::new();
        let state = folder();
        let edge = FakeEdge::start(state.path().to_owned()).await;
        let ca = write(files.dir.path(), "edge-ca.pem", &edge.ca, 0o644);
        let mut tunnel = files.read(json!({"ca_file": ca})).unwrap();
        tunnel.timing = FAST;
        tunnel.probe_addresses = vec![edge.address];
        change(&mut tunnel, &edge);
        let hub = Hub::start_with_services(
            HubConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                state_dir: state.path().to_owned(),
                public_origin: Some(PUBLIC.into()),
                trusted_proxies: HashSet::new(),
                web_root: None,
                session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
                load_limit: None,
                agent_devices: None,
                upload_window: crate::uploads::RATE_WINDOW,
                settings: Default::default(),
                operations: Default::default(),
            },
            limit,
            None,
            None,
            Some(tunnel),
            None,
        )
        .await
        .unwrap();
        *edge.hub.lock().unwrap() = Some(hub.local_addr());
        Self {
            files,
            state,
            edge,
            hub,
        }
    }

    async fn tunnel(&self) -> Value {
        crate::status::ask(self.state.path()).await.unwrap()["hub"]["tunnel"].clone()
    }

    /// Waits for the tunnel's status to show `state` with a problem that says `problem`.
    async fn wait(&self, state: &str, problem: Option<&str>) -> Value {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let tunnel = self.tunnel().await;
            if tunnel["state"] == state
                && problem.is_none_or(|problem| {
                    tunnel["problem"]
                        .as_str()
                        .is_some_and(|said| said.contains(problem))
                })
            {
                return tunnel;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "waiting for {state} {problem:?}: {tunnel}"
            );
            sleep(Duration::from_millis(50)).await;
        }
    }

    fn events(&self) -> Vec<String> {
        self.hub.shared.notices.events.snapshot()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["event"].as_str().unwrap().to_owned())
            .filter(|event| event.starts_with("tunnel."))
            .collect()
    }

    fn ssh_pid(&self) -> Option<i32> {
        self.files.noted("pids").lines().last()?.parse().ok()
    }

    /// Ends the fake ssh as a dropped connection would.
    fn drop_connection(&self) {
        let pid = self.ssh_pid().unwrap();
        // SAFETY: kill has no memory preconditions; the pid is the fake ssh this test started.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: kill with signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Starts ssh in its own folder with nothing from the hub's environment, calls the tunnel up
/// only when the public address reaches this hub, says which side to fix when it does not,
/// starts ssh again after it ends, and stops it with the hub.
#[tokio::test]
async fn supervises_ssh_and_proves_the_public_address() {
    let running = Running::start(64).await;
    let up = running.wait("up", None).await;
    assert_eq!(up["server"], "192.0.2.4:2222");
    assert_eq!(up["remote_port"], 39002);
    assert_eq!(up["problem"], Value::Null);
    assert_eq!(running.events(), ["tunnel.connected"]);
    // ssh ran in the tunnel's private folder, from where the forward's socket path is short.
    // (The fake edge reaches the socket without it, so it may not have noted it yet.)
    while running.ssh_pid().is_none() {
        sleep(Duration::from_millis(20)).await;
    }
    let folder = PathBuf::from(running.files.noted("cwd").trim());
    assert!(
        folder
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(FOLDER)
    );
    assert_eq!(
        folder.canonicalize().unwrap().parent(),
        Some(running.state.path().canonicalize().unwrap().as_path())
    );
    let meta = fs::metadata(&folder).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    let socket = fs::symlink_metadata(folder.join(SOCKET)).unwrap();
    assert_eq!(socket.permissions().mode() & 0o777, 0o600);
    let environment = running.files.noted("env");
    for line in environment.lines() {
        let name = line.split('=').next().unwrap();
        assert!(
            matches!(name, "HOME" | "PATH" | "PWD" | "SHLVL" | "_" | "OLDPWD"),
            "{line}"
        );
    }
    assert!(environment.contains("PATH=/usr/bin:/bin\n"));
    let arguments = running.files.noted("args");
    assert!(arguments.contains("-R\n127.0.0.1:39002:./hub.sock\n192.0.2.4\n"));

    // An edge that answers for another hub, or for none, or with the wrong certificate.
    running.edge.set(Edge::OtherHub);
    running.wait("down", Some(WRONG_HUB)).await;
    assert_eq!(running.events(), ["tunnel.connected", "tunnel.lost"]);
    running.edge.set(Edge::Broken);
    running
        .wait("down", Some("sends it to 127.0.0.1:39002"))
        .await;
    running.edge.set(Edge::WrongName);
    running
        .wait("down", Some("is not issued for fleet.example.test"))
        .await;
    // The request came through, but nobody would see the hub's answers.
    running.edge.set(Edge::AnswerLost);
    running.wait("down", Some(ANSWER_LOST)).await;
    running.edge.set(Edge::Forward);
    running.wait("up", None).await;

    // The server refuses the key, then the port, then has another host key: each says so, and
    // ssh is started again with backoff.
    for (mode, problem) in [
        ("key", KEY_REFUSED),
        ("port", PORT_TAKEN),
        ("changed", HOST_KEY_CHANGED),
    ] {
        running.files.mode(mode);
        if running.tunnel().await["state"] == "up" {
            running.drop_connection();
        }
        // The fake edge reaches the hub without ssh, so a slow refusal would look like a way
        // through.
        running.edge.set(Edge::Broken);
        running.wait("down", Some(problem)).await;
    }
    // Trying again does not make the outage look new.
    let since = running.tunnel().await["since"].clone();
    sleep(Duration::from_millis(1200)).await;
    assert_eq!(running.tunnel().await["since"], since);
    let restarts = running.files.noted("pids").lines().count();
    assert!(restarts >= 4, "{restarts}");
    // The hub keeps serving everything else meanwhile.
    let local = running.hub.local_addr();
    let answer = tether_hub_link::health::response(local, Duration::from_secs(5))
        .await
        .unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200 "));

    running.files.mode("run");
    // The way through opens only once an ssh is connected, or the last refused one would count.
    while running.ssh_pid() != running.files.noted("connected").trim().parse().ok() {
        sleep(Duration::from_millis(20)).await;
    }
    running.edge.set(Edge::Forward);
    running.wait("up", None).await;
    let pid = running.ssh_pid().unwrap();
    assert!(alive(pid));
    let Running {
        files: _files,
        state,
        edge: _edge,
        hub,
    } = running;
    hub.shutdown().await;
    for _ in 0..100 {
        if !alive(pid) {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive(pid), "ssh outlived the hub");
    assert!(
        socket_in(state.path()).is_none(),
        "the tunnel folder stayed"
    );
}

/// One request on the tunnel's socket, as the server's HTTPS proxy sends it.
async fn through(state: &Path, head: &str) -> String {
    let mut stream = UnixStream::connect(socket_in(state).unwrap())
        .await
        .unwrap();
    stream
        .write_all(format!("{head}\r\nconnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    let _ = timeout(Duration::from_secs(5), stream.read_to_string(&mut answer)).await;
    answer
}

/// What comes through the tunnel is a trusted proxy's request for the public name only, never a
/// local one, and shares the hub's connection limit.
#[tokio::test]
async fn requests_through_the_tunnel_are_public_and_share_the_limit() {
    let running = Running::start(2).await;
    running.wait("up", None).await;
    let state = running.state.path();
    let wrong = through(
        state,
        "GET /api/account HTTP/1.1\r\nhost: other.example.test",
    )
    .await;
    assert!(wrong.starts_with("HTTP/1.1 4"), "{wrong}");
    let local = through(state, "GET /api/account HTTP/1.1\r\nhost: localhost").await;
    assert!(local.starts_with("HTTP/1.1 4"), "{local}");
    // No local setup through the tunnel, with or without a client named.
    for forwarded in [
        "",
        "\r\nx-forwarded-for: 127.0.0.1",
        "\r\nx-forwarded-for: 198.51.100.7",
    ] {
        let answer = through(
            state,
            &format!("GET /api/account HTTP/1.1\r\nhost: {HOST}{forwarded}"),
        )
        .await;
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(answer.contains("\"setup\":false"), "{answer}");
    }
    // The probe's sightings tell the tunnel from the hub's other listeners.
    let sightings = Sightings::default();
    sightings.arm("nonce");
    sightings.saw(Some("other"), true);
    sightings.saw(None, true);
    assert_eq!(sightings.seen(), Seen::default());
    sightings.saw(Some("nonce"), false);
    assert_eq!(
        sightings.seen(),
        Seen {
            tunnel: false,
            direct: true
        }
    );
    sightings.saw(Some("nonce"), true);
    assert!(sightings.seen().tunnel);

    // Two connections fill the hub; a third through the tunnel is closed unanswered.
    let socket = socket_in(state).unwrap();
    let held = TcpStream::connect(running.hub.local_addr()).await.unwrap();
    let held_tunnel = UnixStream::connect(&socket).await.unwrap();
    sleep(Duration::from_millis(200)).await;
    let refused = through(state, &format!("GET /healthz HTTP/1.1\r\nhost: {HOST}")).await;
    assert_eq!(refused, "");
    drop((held, held_tunnel));
    sleep(Duration::from_millis(200)).await;
    let answered = through(state, &format!("GET /healthz HTTP/1.1\r\nhost: {HOST}")).await;
    assert!(answered.starts_with("HTTP/1.1 200 "), "{answered}");
    running.hub.shutdown().await;
}

/// The probe tries each of the public name's addresses in turn, each within its share of the
/// time, and tells a public address that leads straight to this hub from the way through the
/// tunnel, without calling the tunnel lost.
#[tokio::test]
async fn tries_every_address_and_tells_a_direct_way_from_the_tunnel() {
    // An address that refuses, one that never answers, then the edge.
    let refused = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_address = silent.local_addr().unwrap();
    let running = Running::start_with(64, |tunnel, edge| {
        tunnel.timing.probe = Duration::from_millis(1500);
        tunnel.probe_addresses = vec![refused, silent_address, edge.address];
    })
    .await;
    running.wait("up", None).await;

    running.edge.set(Edge::Direct);
    let unchecked = running.wait("unchecked", Some(DIRECT)).await;
    assert!(
        unchecked["problem"]
            .as_str()
            .unwrap()
            .contains("ssh is running")
    );
    running.edge.set(Edge::Forward);
    running.wait("up", None).await;
    assert_eq!(running.events(), ["tunnel.connected"]);

    // Only addresses that do not lead to a hub: the edge's problem, not a lookup's.
    running.edge.set(Edge::Broken);
    running
        .wait("down", Some("sends it to 127.0.0.1:39002"))
        .await;
    assert_eq!(running.events(), ["tunnel.connected", "tunnel.lost"]);
    drop(silent);
    running.hub.shutdown().await;
}

/// A single failed probe after the tunnel was up, such as one the server's proxy drops while it
/// reloads, neither reports the tunnel down nor records it lost.
#[tokio::test]
async fn one_lost_probe_is_not_a_lost_tunnel() {
    let running = Running::start(64).await;
    running.wait("up", None).await;
    running.edge.set(Edge::BrokenOnce);
    while *running.edge.mode.lock().unwrap() == Edge::BrokenOnce {
        sleep(Duration::from_millis(20)).await;
    }
    // The next probe comes after `retry`, the one after that after `steady`.
    for _ in 0..20 {
        assert_eq!(running.tunnel().await["state"], "up");
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(running.events(), ["tunnel.connected"]);
    running.hub.shutdown().await;
}

/// The public address leading straight to the hub does not make a server that `ssh` cannot reach
/// look connected.
#[tokio::test]
async fn a_direct_way_does_not_hide_an_unreachable_server() {
    let running = Running::start_with(64, |tunnel, _| {
        tunnel.timing.settled = Duration::from_secs(1);
    })
    .await;
    running.wait("up", None).await;
    while running.ssh_pid().is_none() {
        sleep(Duration::from_millis(20)).await;
    }
    running.files.mode("unreachable");
    running.edge.set(Edge::Direct);
    running.drop_connection();
    running.wait("down", Some(UNREACHABLE)).await;
    for _ in 0..25 {
        let tunnel = running.tunnel().await;
        assert_ne!(tunnel["state"], "unchecked", "{tunnel}");
        sleep(Duration::from_millis(50)).await;
    }
    running.files.mode("run");
    running.wait("unchecked", Some(DIRECT)).await;
    running.hub.shutdown().await;
}

/// The hub starts `ssh` again when it cannot learn how the last one ended, and leaves none behind.
#[tokio::test]
async fn starts_ssh_again_when_waiting_for_it_fails() {
    let running = Running::start(64).await;
    let mut stolen = false;
    for _ in 0..50 {
        let started = running.files.noted("pids").lines().count();
        while running.tunnel().await["state"] != "up" || running.ssh_pid().is_none() {
            sleep(Duration::from_millis(20)).await;
        }
        let ssh = running.ssh_pid().unwrap();
        // The wrapper leads the group. Taking its exit status first makes the hub's own wait fail.
        // SAFETY: getpgid has no memory preconditions.
        let wrapper = unsafe { libc::getpgid(ssh) };
        assert!(wrapper > 1 && i32::try_from(std::process::id()) != Ok(wrapper));
        let thief = std::thread::spawn(move || {
            let mut status = 0;
            // SAFETY: status is writable, and the wrapper is a child of this process.
            unsafe { libc::waitpid(wrapper, &raw mut status, 0) == wrapper }
        });
        sleep(Duration::from_millis(50)).await;
        // SAFETY: kill has no memory preconditions; the wrapper is one this test's hub started.
        unsafe {
            libc::kill(wrapper, libc::SIGKILL);
        }
        stolen = tokio::task::spawn_blocking(move || thief.join().unwrap())
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while alive(ssh) || running.files.noted("pids").lines().count() <= started.max(1) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "ssh did not start again (its status was taken: {stolen})"
            );
            sleep(Duration::from_millis(20)).await;
        }
        if stolen {
            break;
        }
    }
    assert!(stolen, "the hub always learned how ssh ended first");
    running.wait("up", None).await;
    running.hub.shutdown().await;
}

#[tokio::test]
async fn setup_preflight_shutdown_keeps_a_different_listener_at_the_tunnel_path() {
    let files = Files::new();
    let state = folder();
    let bound = files.read(json!({})).unwrap().bind(state.path()).unwrap();
    let path = bound.folder.0.join(SOCKET);
    fs::rename(&path, state.path().join("first")).unwrap();
    let _replacement = std::os::unix::net::UnixListener::bind(&path).unwrap();
    drop(bound);
    std::os::unix::net::UnixStream::connect(&path).unwrap();
}

/// Only what an earlier run left goes when a hub starts, never an operator's own files.
#[tokio::test]
async fn removes_only_the_folders_a_run_left() {
    let files = Files::new();
    let state = folder();
    let left = state.path().join("tunnel-abc123");
    fs::create_dir(&left).unwrap();
    drop(std::os::unix::net::UnixListener::bind(left.join(SOCKET)).unwrap());
    let own = state.path().join("tunnel-keys");
    fs::create_dir(&own).unwrap();
    write(&own, "id_tunnel", "key", 0o600);
    write(&own, SOCKET, "keep", 0o600);
    let link = state.path().join("tunnel-linked");
    fs::create_dir(&link).unwrap();
    std::os::unix::fs::symlink(own.join(SOCKET), link.join(SOCKET)).unwrap();
    let other = state.path().join("tunnel-def456");
    fs::create_dir(&other).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(other.join(SOCKET)).unwrap();
    let bound = files.read(json!({})).unwrap().bind(state.path()).unwrap();
    assert!(!left.exists());
    assert!(other.join(SOCKET).exists());
    assert_eq!(fs::read(own.join("id_tunnel")).unwrap(), b"key");
    assert_eq!(fs::read(own.join(SOCKET)).unwrap(), b"keep");
    assert_eq!(fs::read_link(link.join(SOCKET)).unwrap(), own.join(SOCKET));
    write(&bound.folder.0, "keep", "mine", 0o600);
    let saved = bound.folder.0.clone();
    drop(bound);
    assert_eq!(fs::read(saved.join("keep")).unwrap(), b"mine");
    assert!(!saved.join(SOCKET).exists());
}

#[test]
fn reads_what_ssh_says() {
    let said = |lines: &[&str]| {
        let mut said = Said::default();
        for line in lines {
            said.note(line.as_bytes());
        }
        said
    };
    let changed = said(&[
        "@@@@@@@@@@",
        "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @",
        "Host key verification failed.\r\n",
    ]);
    assert_eq!(changed.problem.unwrap().1, HOST_KEY_CHANGED);
    assert_eq!(
        changed.last.as_deref(),
        Some("Host key verification failed.")
    );
    let unknown = said(&[
        "No ED25519 host key is known for [192.0.2.4]:2222 and you have requested strict checking.",
        "Host key verification failed.",
    ]);
    assert_eq!(unknown.problem.unwrap().1, HOST_KEY_UNKNOWN);
    let refused = said(&["ssh: connect to host 192.0.2.4 port 2222: Connection refused"]);
    assert_eq!(refused.problem.unwrap().1, UNREACHABLE);
    let long = said(&[&format!("x\u{1b}[31m{}", "y".repeat(400))]);
    assert_eq!(long.last.as_ref().unwrap().len(), MAX_SAID);
    assert!(!long.last.unwrap().contains('\u{1b}'));
    assert!(said(&["Timeout, server not responding."]).problem.is_none());
}
