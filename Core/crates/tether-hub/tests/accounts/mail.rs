use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const WEB: &str = "https://team.example.test";
const ADMIN: &str = "admin@example.com";

struct Relay {
    listener: TcpListener,
    acceptor: TlsAcceptor,
    wrapper: bool,
    password: String,
}

async fn next(stream: &mut (impl AsyncBufRead + Unpin)) -> String {
    let mut text = String::new();
    assert!(stream.read_line(&mut text).await.unwrap() > 0);
    text.trim_end().to_string()
}

async fn say(stream: &mut (impl AsyncWrite + Unpin), line: &str) {
    stream.write_all(line.as_bytes()).await.unwrap();
    stream.write_all(b"\r\n").await.unwrap();
}

impl Relay {
    async fn receive(&self, accept: bool) -> String {
        let (stream, client) = self.listener.accept().await.unwrap();
        assert!(client.ip().is_loopback());
        let stream = if self.wrapper {
            stream
        } else {
            let mut plain = BufReader::new(stream);
            say(&mut plain, "220 test").await;
            assert!(next(&mut plain).await.starts_with("EHLO "));
            say(&mut plain, "250-test\r\n250 STARTTLS").await;
            assert!(next(&mut plain).await == "STARTTLS");
            say(&mut plain, "220 start now").await;
            plain.into_inner()
        };
        let mut stream = BufReader::new(self.acceptor.accept(stream).await.unwrap());
        if self.wrapper {
            say(&mut stream, "220 test").await;
        }
        assert!(next(&mut stream).await.starts_with("EHLO "));
        say(&mut stream, "250-test\r\n250 AUTH PLAIN").await;
        let auth = next(&mut stream).await;
        let expected = base64::engine::general_purpose::STANDARD
            .encode(format!("\0tester\0{}", self.password));
        assert!(auth == format!("AUTH PLAIN {expected}"));
        say(&mut stream, "235 accepted").await;
        assert!(
            next(&mut stream)
                .await
                .starts_with("MAIL FROM:<hub@example.test>")
        );
        say(&mut stream, "250 ok").await;
        assert!(next(&mut stream).await == "RCPT TO:<tester@example.com>");
        say(&mut stream, "250 ok").await;
        assert!(next(&mut stream).await == "DATA");
        say(&mut stream, "354 ready").await;
        let mut message = String::new();
        loop {
            let line = next(&mut stream).await;
            if line == "." {
                break;
            }
            message.push_str(&line);
            message.push('\n');
            assert!(message.len() < 4096);
        }
        if accept {
            say(&mut stream, "250 accepted").await;
            if next(&mut stream).await == "QUIT" {
                say(&mut stream, "221 done").await;
            }
        }
        // Otherwise drop the connection after DATA with no acknowledgment.
        let (headers, body) = message.split_once("\n\n").unwrap();
        assert!(headers.contains("Content-Transfer-Encoding: base64"));
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(body.replace('\n', ""))
                .unwrap(),
        )
        .unwrap()
    }
}

struct Service {
    relay: Relay,
    hub: tokio::process::Child,
    view: support::View,
    _dir: tempfile::TempDir,
}

impl Service {
    async fn start(wrapper: bool) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("hub-mail-")
            .tempdir_in("/tmp")
            .unwrap();
        let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let ca = dir.path().join("relay.pem");
        std::fs::write(&ca, key.cert.pem()).unwrap();
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![key.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
            )
            .unwrap();
        let password = tether_hub::secrets::random_secret();
        let secret = dir.path().join("smtp-secret");
        std::fs::write(&secret, format!("{password}\n")).unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = dir.path().join("hub");
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"));
        command
            .env_clear()
            .env("TETHER_HUB_ADMIN_EMAIL", ADMIN)
            .env("TETHER_HUB_ADMIN_PASSWORD", PASSWORD)
            .args([
                "serve",
                "--public-origin",
                WEB,
                "--listen",
                "127.0.0.1:0",
                "--state-dir",
            ])
            .arg(&state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if wrapper {
            let file = dir.path().join("smtp.json");
            std::fs::write(
                &file,
                json!({"host":"127.0.0.1","port":port, "from":"hub@example.test",
                 "user":"tester","password_file":secret,"ca_file":ca})
                .to_string(),
            )
            .unwrap();
            command.env("TETHER_HUB_SMTP_CONFIG", file);
        } else {
            command
                .env("TETHER_HUB_SMTP_HOST", "127.0.0.1")
                .env("TETHER_HUB_SMTP_PORT", port.to_string())
                .env("TETHER_HUB_SMTP_FROM", "hub@example.test")
                .env("TETHER_HUB_SMTP_SECURE", "false")
                .env("TETHER_HUB_SMTP_USER", "tester")
                .env("TETHER_HUB_SMTP_PASSWORD_FILE", secret)
                .env("TETHER_HUB_SMTP_CA_FILE", ca);
        }
        let mut hub = command.spawn().unwrap();
        let pid = hub.id().unwrap();
        let view = tokio::time::timeout(WAIT, async {
            loop {
                assert!(
                    hub.try_wait().unwrap().is_none(),
                    "the private hub stopped at startup"
                );
                if let Ok(status) = tether_hub::status::ask(&state).await {
                    break Fleet::view(status["hub"]["listen"].as_str().unwrap().parse().unwrap());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(hub.id(), Some(pid));
        Self {
            relay: Relay {
                listener,
                acceptor: TlsAcceptor::from(Arc::new(config)),
                wrapper,
                password,
            },
            hub,
            view,
            _dir: dir,
        }
    }

    async fn request(&self, who: &str, payload: Option<Value>) -> Answer {
        self.view
            .send(
                if payload.is_some() { "POST" } else { "GET" },
                "/api/account",
                &[
                    ("host", "team.example.test"),
                    ("origin", WEB),
                    ("cookie", who),
                    ("content-type", "application/json"),
                    ("x-forwarded-host", "outside.invalid"),
                ],
                payload.map_or_else(String::new, |v| v.to_string()),
            )
            .await
    }

    async fn send(&self, who: &str, input: Value, accepted: bool) -> (Value, Value) {
        let (reply, message) = tokio::time::timeout(WAIT, async {
            let check = async {
                let action = input["action"].clone();
                let reply = self.request(who, Some(input)).await;
                assert_eq!(
                    reply.status,
                    StatusCode::OK,
                    "request {action}, implicit TLS {}",
                    self.relay.wrapper
                );
                assert_eq!(
                    reply.json()["delivery"],
                    if accepted { "accepted" } else { "unconfirmed" },
                    "request {action}, implicit TLS {}",
                    self.relay.wrapper
                );
                reply
            };
            tokio::join!(check, self.relay.receive(accepted))
        })
        .await
        .expect("the private relay got the message");
        let result = reply.json();
        let links = message
            .lines()
            .filter(|s| s.starts_with("https://"))
            .collect::<Vec<_>>();
        assert_eq!(links.len(), 1);
        assert!(links[0].starts_with(WEB));
        assert!(!message.contains("outside.invalid") && !message.contains(&self.relay.password));
        assert!(result["expires"].as_i64().is_some());
        if accepted {
            assert_eq!(result["delivery"], "accepted");
            assert!(result.get("link").is_none());
        } else {
            assert_eq!(result["delivery"], "unconfirmed");
            assert!(result["link"] == links[0]);
        }
        (result, json!({"link":links[0]}))
    }
}

#[tokio::test]
async fn independent_relays_deliver_once_over_tls_and_required_starttls() {
    async fn exercise(wrapper: bool) {
        let mut service = Service::start(wrapper).await;
        let admin = cookie(
            service
                .request(
                    "",
                    Some(json!({"action":"sign_in","email":ADMIN,"password":PASSWORD})),
                )
                .await,
        );
        assert_eq!(
            service.request(&admin, None).await.json()["email_delivery"],
            true
        );
        let invite =
            json!({"action":"invite","role":"qa","email":"tester@example.com","email_link":true});
        let (_, first) = service.send(&admin, invite.clone(), true).await;
        assert!(first["link"].as_str().unwrap().contains("/accept#"));
        let bad =
            json!({"action":"invite","role":"qa","email":"a,b@example.com","email_link":true});
        assert_eq!(
            service.request(&admin, Some(bad)).await.status,
            StatusCode::BAD_REQUEST
        );
        let tester = cookie(service.request("", Some(accept(&first))).await);
        assert_ne!(
            service.request("", Some(accept(&first))).await.status,
            StatusCode::OK
        );
        let me = service.request(&tester, None).await.json();
        assert!(me.get("email_delivery").is_none());
        assert_eq!(
            service.request(&tester, Some(invite)).await.status,
            StatusCode::FORBIDDEN
        );
        let reset = json!({"action":"reset","id":me["profile"]["id"],"email_link":true});
        let (_, previous) = service.send(&admin, reset.clone(), true).await;
        let (_, latest) = service.send(&admin, reset, false).await;
        assert!(latest["link"].as_str().unwrap().contains("/reset#"));
        assert_ne!(
            service.request("", Some(accept(&previous))).await.status,
            StatusCode::OK
        );
        assert_eq!(
            service.request("", Some(accept(&latest))).await.status,
            StatusCode::OK
        );
        assert!(
            service
                .request(&tester, None)
                .await
                .json()
                .get("profile")
                .is_none()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(150), service.relay.listener.accept())
                .await
                .is_err()
        );
        service.hub.kill().await.unwrap();
        let output = service.hub.wait_with_output().await.unwrap();
        let log = String::from_utf8_lossy(&output.stderr);
        assert!(!log.contains(&service.relay.password) && !log.contains("tester@example.com"));
        for item in [first, previous, latest] {
            let secret = item["link"].as_str().unwrap().split_once('#').unwrap().1;
            assert!(!log.contains(secret));
        }
    }
    tokio::join!(exercise(true), exercise(false));
}

#[tokio::test]
async fn no_credentials_or_mail_without_starttls_and_no_retry_after_replacing_a_link() {
    let mut service = Service::start(false).await;
    let admin = cookie(
        service
            .request(
                "",
                Some(json!({"action":"sign_in","email":ADMIN,"password":PASSWORD})),
            )
            .await,
    );
    let send =
        json!({"action":"invite","role":"qa","email":"tester@example.com","email_link":true});
    let no_tls = async {
        let (socket, _) = service.relay.listener.accept().await.unwrap();
        let mut plain = BufReader::new(socket);
        say(&mut plain, "220 test").await;
        assert!(next(&mut plain).await.starts_with("EHLO "));
        say(&mut plain, "250-test\r\n250 AUTH PLAIN").await;
        let mut command = String::new();
        if plain.read_line(&mut command).await.unwrap_or(0) > 0 {
            assert!(command.trim() == "QUIT");
            say(&mut plain, "221 closed").await;
        }
    };
    let (reply, ()) = tokio::time::timeout(WAIT, async {
        tokio::join!(service.request(&admin, Some(send.clone())), no_tls)
    })
    .await
    .unwrap();
    assert_eq!(reply.status, StatusCode::OK);
    let original = reply.json();
    assert_eq!(original["delivery"], "unconfirmed");
    assert!(original["link"].as_str().unwrap().starts_with(WEB));

    // The old HTTP request cannot reveal a fallback link after a second
    // administrator action replaces it while the transport is waiting.
    let replace = async {
        let (connection, _) = service.relay.listener.accept().await.unwrap();
        let manual = json!({"action":"invite","role":"qa","email":"tester@example.com"});
        let result = service.request(&admin, Some(manual)).await;
        assert_eq!(result.status, StatusCode::OK);
        drop(connection);
        result.json()
    };
    let (stale, latest) = tokio::time::timeout(WAIT, async {
        tokio::join!(service.request(&admin, Some(send)), replace)
    })
    .await
    .unwrap();
    assert_eq!(stale.status, StatusCode::FORBIDDEN);
    assert!(stale.json().get("link").is_none());
    assert_eq!(
        service.request("", Some(accept(&original))).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        service.request("", Some(accept(&latest))).await.status,
        StatusCode::OK
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(150), service.relay.listener.accept())
            .await
            .is_err()
    );
    service.hub.kill().await.unwrap();
}

#[tokio::test]
async fn a_different_relay_certificate_cannot_receive_the_invitation() {
    let mut service = Service::start(true).await;
    let admin = cookie(
        service
            .request(
                "",
                Some(json!({"action":"sign_in","email":ADMIN,"password":PASSWORD})),
            )
            .await,
    );
    let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![other.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(other.signing_key.serialize_der()).into(),
        )
        .unwrap();
    let wrong = async {
        let (stream, _) = service.relay.listener.accept().await.unwrap();
        assert!(
            TlsAcceptor::from(Arc::new(config))
                .accept(stream)
                .await
                .is_err()
        );
    };
    let send =
        json!({"action":"invite","role":"qa","email":"tester@example.com","email_link":true});
    let (reply, ()) = tokio::time::timeout(WAIT, async {
        tokio::join!(service.request(&admin, Some(send)), wrong)
    })
    .await
    .unwrap();
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json()["delivery"], "unconfirmed");
    assert!(reply.json()["link"].as_str().unwrap().starts_with(WEB));
    service.hub.kill().await.unwrap();
}

#[tokio::test]
async fn email_delivery_defaults_to_manual_and_requires_an_operator_transport() {
    let fleet = Fleet::start("mail-off").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let make = |enabled| {
        json!({"action":"invite", "role":"developer",
        "email":"Tester@example.com","email_link":enabled})
    };
    let reply = action(&fleet, &admin, make(false)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let link = reply.json();
    assert!(link["link"].as_str().unwrap().starts_with("/accept#"));
    assert!(link.get("delivery").is_none());
    let before = pending(&fleet, &admin).await;
    let unavailable = action(&fleet, &admin, make(true)).await;
    assert_eq!(unavailable.status, StatusCode::BAD_REQUEST);
    assert!(unavailable.json().get("link").is_none());
    assert_eq!(pending(&fleet, &admin).await, before);
    let tester = cookie(action(&fleet, "", accept(&link)).await);
    let profile = fleet.get("/api/account", &tester).await.json();
    assert!(profile.get("email_delivery").is_none());
    assert_eq!(
        action(&fleet, &tester, make(true)).await.status,
        StatusCode::FORBIDDEN
    );
    let target = &profile["profile"]["id"];
    let reset = |enabled| json!({"action":"reset","id":target,"email_link":enabled});
    let reply = action(&fleet, &admin, reset(false)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        action(&fleet, &admin, reset(true)).await.status,
        StatusCode::BAD_REQUEST
    );
    let reset_link = reply.json();
    assert!(reset_link["link"].as_str().unwrap().starts_with("/reset#"));
    assert_eq!(
        action(&fleet, "", accept(&reset_link)).await.status,
        StatusCode::OK
    );
    assert_ne!(
        action(&fleet, "", accept(&reset_link)).await.status,
        StatusCode::OK
    );
}
