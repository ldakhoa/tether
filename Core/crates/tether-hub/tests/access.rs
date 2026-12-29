//! Exercise certificate lifecycle through the same command an operator invokes.
use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rcgen::{CertificateParams, KeyPair, date_time_ymd};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde_json::Value;
use tether_hub::{admin, command, status};
use tether_hub_link::protocol::{CONTROL_PATH, HostMessage, HubMessage, PROTOCOL_VERSION};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tokio_tungstenite::{WebSocketStream, client_async};

const HOST: &str = "team.example.test";
const ORIGIN: &str = "https://team.example.test:7443";

struct State(tempfile::TempDir);

struct Files {
    cert: PathBuf,
    key: PathBuf,
}

impl State {
    fn new() -> Self {
        // Leave room for the hub's Unix status socket on macOS.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn issue(&self, name: &str, host: &str, expired: bool) -> Files {
        let mut params = CertificateParams::new(vec![host.into()]).unwrap();
        if expired {
            params.not_after = date_time_ymd(2010, 1, 1);
        }
        let pair = KeyPair::generate().unwrap();
        let cert = self.path(&format!("{name}.pem"));
        let key = self.path(&format!("{name}.key"));
        fs::write(&cert, params.self_signed(&pair).unwrap().pem()).unwrap();
        fs::write(&key, pair.serialize_pem()).unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        Files { cert, key }
    }

    fn invoke(&self, command: &str, origin: &str, files: &[&Path], success: bool) -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_tether-hub"))
            .env_clear()
            .arg("--state-dir")
            .arg(self.0.path())
            .args(["access", command])
            .args(files)
            .args(["--public-origin", origin, "--json"])
            .output()
            .unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        let error = String::from_utf8(result.stderr).unwrap();
        for text in [&out, &error] {
            assert!(!text.contains(&*self.0.path().to_string_lossy()));
            assert!(!text.contains("PRIVATE KEY"));
        }
        assert_eq!(result.status.success(), success, "{command} {out} {error}");
        if out.is_empty() {
            assert!(!success);
            assert!(!error.is_empty());
            Value::Null
        } else {
            serde_json::from_str(&out).unwrap()
        }
    }

    fn put(&self, command: &str, files: &Files, success: bool) -> Value {
        self.invoke(
            command,
            ORIGIN,
            &[&files.cert, &files.key, &files.cert],
            success,
        )
    }

    fn manifest(&self) -> Vec<u8> {
        fs::read(self.path("access.json")).unwrap()
    }
}

#[test]
fn import_rotate_recheck_and_restore_without_leaking_files() {
    let state = State::new();
    let one = state.issue("one", HOST, false);
    let two = state.issue("two", HOST, false);
    state.invoke("status", ORIGIN, &[], false);
    state.put("replace", &one, false);
    assert!(!state.path("access.json").exists());
    let first = state.put("import", &one, true);
    assert_eq!(first["origin"], ORIGIN);
    assert_eq!(first["valid"], true);
    assert_eq!(first["canRollback"], false);
    assert_eq!(first["renewSoon"], false);
    assert_eq!(first["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(
        fs::metadata(state.path("access.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(
        !String::from_utf8(state.manifest())
            .unwrap()
            .contains("PRIVATE KEY")
    );
    assert_eq!(state.invoke("status", ORIGIN, &[], true), first);
    state.invoke("rollback", ORIGIN, &[], false);
    state.put("import", &two, false);
    state.put("replace", &one, false);
    let second = state.put("replace", &two, true);
    assert_eq!(second["canRollback"], true);
    let other = "https://other.example.test";
    assert_eq!(state.invoke("status", other, &[], false)["valid"], false);
    state.invoke("rollback", other, &[], false);
    assert_eq!(state.invoke("status", ORIGIN, &[], true), second);
    assert_ne!(first["sha256"], second["sha256"]);
    let restored = state.invoke("rollback", ORIGIN, &[], true);
    assert_eq!(restored["sha256"], first["sha256"]);
    // Imported certificates have no renewal to pause.
    assert_eq!(restored["renewalsPaused"], false);
    assert_eq!(state.invoke("resume", ORIGIN, &[], true), restored);
    let current = state.manifest();
    fs::write(&two.cert, "broken").unwrap();
    assert_eq!(
        state.invoke("status", ORIGIN, &[], true)["canRollback"],
        false
    );
    state.invoke("rollback", ORIGIN, &[], false);
    assert_eq!(current, state.manifest());
    fs::rename(&one.key, state.path("removed")).unwrap();
    assert_eq!(state.invoke("status", ORIGIN, &[], false)["valid"], false);
}

#[test]
fn invalid_candidates_leave_state_unchanged_and_a_damaged_current_can_be_replaced() {
    let state = State::new();
    let good = state.issue("current", HOST, false);
    let next = state.issue("next", HOST, false);
    let other = state.issue("other", "other.example.test", false);
    let old = state.issue("expired", HOST, true);
    state.put("import", &good, true);
    let current = state.manifest();
    let paths = [&next.cert as &Path, &next.key, &next.cert];
    state.invoke("replace", "http://team.example.test:7443", &paths, false);
    state.invoke("replace", "https://team.example.test", &paths, false);
    state.put("replace", &other, false);
    state.put("replace", &old, false);
    state.invoke(
        "replace",
        ORIGIN,
        &[&next.cert, &good.key, &next.cert],
        false,
    );
    state.invoke(
        "replace",
        ORIGIN,
        &[&next.cert, &next.key, &other.cert],
        false,
    );
    let alias = state.path("alias");
    symlink(&next.key, &alias).unwrap();
    state.invoke("replace", ORIGIN, &[&next.cert, &alias, &next.cert], false);
    fs::set_permissions(&next.key, fs::Permissions::from_mode(0o644)).unwrap();
    state.put("replace", &next, false);
    fs::set_permissions(&next.key, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(current, state.manifest());
    fs::copy(&old.cert, &good.cert).unwrap();
    assert_eq!(state.invoke("status", ORIGIN, &[], false)["valid"], false);
    let repaired = state.put("replace", &next, true);
    assert_eq!(repaired["canRollback"], false);
    assert_eq!(repaired["valid"], true);
}

#[test]
fn a_certificate_of_a_trial_is_refused_with_its_own_sentence() {
    let state = State::new();
    let mut params = CertificateParams::new(vec![HOST.into()]).unwrap();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "(STAGING) Test Authority");
    let pair = KeyPair::generate().unwrap();
    let files = Files {
        cert: state.path("trial.pem"),
        key: state.path("trial.key"),
    };
    fs::write(&files.cert, params.self_signed(&pair).unwrap().pem()).unwrap();
    fs::write(&files.key, pair.serialize_pem()).unwrap();
    fs::set_permissions(&files.key, fs::Permissions::from_mode(0o600)).unwrap();
    let import = |command: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_tether-hub"))
            .args(["--state-dir", state.0.path().to_str().unwrap()])
            .args(["--public-origin", ORIGIN, "access", command])
            .args([&files.cert, &files.key, &files.cert])
            .output()
            .unwrap();
        assert!(!result.status.success());
        String::from_utf8(result.stderr).unwrap()
    };
    assert!(import("import").contains("comes from a trial"));
    assert!(!state.path("access.json").exists());
    let good = state.issue("good", HOST, false);
    state.put("import", &good, true);
    let current = state.manifest();
    assert!(import("replace").contains("comes from a trial"));
    assert_eq!(state.manifest(), current);
}

#[test]
fn an_interrupted_trial_deletes_its_folder_and_changes_nothing() {
    let state = State::new();
    let tools = State::new();
    let temporary = tools.path("temporary");
    fs::create_dir(&temporary).unwrap();
    let put = |name: &str, text: &str, mode| {
        fs::write(tools.path(name), text).unwrap();
        fs::set_permissions(tools.path(name), fs::Permissions::from_mode(mode)).unwrap();
        tools.path(name)
    };
    let started = tools.path("started");
    let client = put(
        "lego",
        &format!("#!/bin/sh\necho > '{}'\nexec sleep 30\n", started.display()),
        0o700,
    );
    let token = put("token", "sample-token", 0o600);
    let config = serde_json::json!({"lego":client,"email":"team@example.test",
        "provider":"cloudflare","token_file":token,"accept_terms":true});
    let config = put("dns.json", &config.to_string(), 0o600);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tether-hub"))
        .args(["--state-dir", state.0.path().to_str().unwrap()])
        .args(["--public-origin", ORIGIN, "access", "issue", "--staging"])
        .args(["--config", config.to_str().unwrap()])
        .env("TMPDIR", &temporary)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let limit = std::time::Instant::now() + WAIT;
    while !started.exists() {
        assert!(
            std::time::Instant::now() < limit,
            "the client never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 1);
    // SAFETY: signals the child started above, which has not been waited for.
    unsafe { libc::kill(child.id().cast_signed(), libc::SIGINT) };
    let mut message = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut message).unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(message.contains("interrupted"), "{message}");
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
    assert_eq!(fs::read_dir(state.0.path()).unwrap().count(), 0);
}

const WAIT: Duration = Duration::from_secs(12);

async fn secure(address: SocketAddr, trusted: &Files) -> std::io::Result<TlsStream<TcpStream>> {
    let der = CertificateDer::from_pem_slice(&fs::read(&trusted.cert)?).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(der).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let stream = TcpStream::connect(address).await?;
    TlsConnector::from(Arc::new(config))
        .connect(HOST.try_into().unwrap(), stream)
        .await
}

async fn request(address: SocketAddr, trusted: &Files, headers: &str) -> String {
    let mut connection = secure(address, trusted).await.unwrap();
    let head = format!("GET /healthz HTTP/1.1\r\n{headers}\r\nConnection: close\r\n\r\n");
    connection.write_all(head.as_bytes()).await.unwrap();
    let mut response = String::new();
    timeout(WAIT, connection.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    response
}

async fn until_status(state: &State, ready: impl Fn(&Value) -> bool, reason: &str) {
    timeout(WAIT, async {
        loop {
            if ready(&status::ask(state.0.path()).await.unwrap()) {
                return;
            }
            // real-time: the local status socket reports snapshots, without a change stream.
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect(reason);
}

async fn until_serving(state: &State, wanted: &Value, error: bool) {
    until_status(
        state,
        |response| {
            let active = &response["hub"]["https"];
            active["sha256"] == wanted["sha256"] && active["reload_error"].is_string() == error
        },
        "HTTPS rotation did not reach local status",
    )
    .await;
}

async fn connect_peer(
    address: SocketAddr,
    authority: &str,
    trusted: &Files,
    token: &str,
) -> WebSocketStream<TlsStream<TcpStream>> {
    let mut upgrade = format!("wss://{authority}{CONTROL_PATH}")
        .into_client_request()
        .unwrap();
    upgrade
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut control, _) = client_async(upgrade, secure(address, trusted).await.unwrap())
        .await
        .unwrap();
    let hello = HostMessage::Hello {
        protocol: PROTOCOL_VERSION,
        tether_version: "0.0.0".into(),
        features: Vec::new(),
        machine: None,
    };
    control
        .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
        .await
        .unwrap();
    let reply = timeout(WAIT, control.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        serde_json::from_str::<HubMessage>(reply.to_text().unwrap()).unwrap(),
        HubMessage::Welcome { .. }
    ));
    control
}

async fn until_connected(state: &State, id: &str, connected: bool) {
    until_status(
        state,
        |view| {
            view["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|host| host["id"] == id && host["connected"] == connected)
        },
        "WSS host connection did not reach local status",
    )
    .await;
}

#[tokio::test]
async fn live_https_and_wss_share_admission_and_survive_certificate_rotation() {
    let state = State::new();
    let one = state.issue("first", HOST, false);
    let two = state.issue("second", HOST, false);
    let bound = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = bound.local_addr().unwrap();
    let authority = format!("{HOST}:{}", address.port());
    let origin = format!("https://{authority}");
    let settings = command::Settings::default()
        .with_option("state-dir", state.0.path().to_string_lossy())
        .with_option("public-origin", origin.clone())
        .with_option("https", "127.0.0.1")
        .with_option("listen", "127.0.0.1:0");
    assert!(command::start(&settings, None).await.is_err());
    let first = state.invoke("import", &origin, &[&one.cert, &one.key, &one.cert], true);
    // Binding failures are terminal. No fallback address or cleartext server.
    assert!(command::start(&settings, None).await.is_err());
    drop(bound);
    for invalid in [
        settings
            .clone()
            .with_option("public-origin", "https://other.example.test"),
        settings.clone().with_option("listen", "0.0.0.0:0"),
        settings.clone().with_option("https", "0.0.0.0"),
    ] {
        assert!(command::start(&invalid, None).await.is_err());
    }
    let (host, token) = admin::add_host(&settings.open_state().unwrap(), "Peer").unwrap();
    let (peer, other_token) = admin::add_host(&settings.open_state().unwrap(), "Second").unwrap();
    let hub = command::start(&settings, None).await.unwrap();
    until_serving(&state, &first, false).await;
    assert!(secure(address, &two).await.is_err());
    let normal = format!("Host: {authority}");
    assert!(
        request(address, &one, &normal)
            .await
            .starts_with("HTTP/1.1 200")
    );
    let forged = format!("Host: localhost\r\nX-Forwarded-Host: {authority}");
    assert!(
        request(address, &one, &forged)
            .await
            .starts_with("HTTP/1.1 421")
    );
    let other = format!("{normal}\r\nOrigin: http://127.0.0.1");
    assert!(
        request(address, &one, &other)
            .await
            .starts_with("HTTP/1.1 403")
    );
    let upgrade = format!("wss://{authority}{CONTROL_PATH}")
        .into_client_request()
        .unwrap();
    let refusal = client_async(upgrade, secure(address, &one).await.unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(refusal, tokio_tungstenite::tungstenite::Error::Http(response) if response.status()==401)
    );
    let mut control = connect_peer(address, &authority, &one, &token).await;
    let mut reconnecting = connect_peer(address, &authority, &one, &other_token).await;
    reconnecting.close(None).await.unwrap();
    until_connected(&state, &peer.id, false).await;
    let second = state.invoke("replace", &origin, &[&two.cert, &two.key, &two.cert], true);
    until_serving(&state, &second, false).await;
    assert!(secure(address, &one).await.is_err());
    assert!(
        request(address, &two, &normal)
            .await
            .starts_with("HTTP/1.1 200")
    );
    // Another client can rejoin over WSS with the rotated identity while the first stays online.
    let mut rejoined = connect_peer(address, &authority, &two, &other_token).await;
    until_connected(&state, &peer.id, true).await;
    until_connected(&state, &host.id, true).await;
    rejoined.close(None).await.unwrap();

    // A damaged manifest can neither evict a valid in-memory identity nor
    // silently install an unchecked one.
    let valid = state.manifest();
    fs::write(state.path("access.json"), "{}").unwrap();
    until_serving(&state, &second, true).await;
    assert!(
        request(address, &two, &normal)
            .await
            .starts_with("HTTP/1.1 200")
    );
    fs::write(state.path("access.json"), valid).unwrap();
    state.invoke("rollback", &origin, &[], true);
    until_serving(&state, &first, false).await;
    assert!(
        request(address, &one, &normal)
            .await
            .starts_with("HTTP/1.1 200")
    );
    assert!(secure(address, &two).await.is_err());
    control
        .send(Message::Ping(vec![1, 2, 3].into()))
        .await
        .unwrap();
    timeout(WAIT, async {
        loop {
            let reply = control.next().await.unwrap().unwrap();
            if let Message::Pong(bytes) = reply {
                assert_eq!(&bytes[..], &[1, 2, 3]);
                break;
            }
        }
    })
    .await
    .expect("the original WSS control connection remains usable");
    let view = status::ask(state.0.path()).await.unwrap();
    assert!(
        view["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["id"] == host.id && h["connected"] == true)
    );
    control.close(None).await.unwrap();
    hub.shutdown().await;
    assert!(TcpStream::connect(address).await.is_err());
}
