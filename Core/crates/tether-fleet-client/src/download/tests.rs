use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rcgen::{CertificateParams, KeyPair, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// What the server's file holds.
pub(crate) const BODY: &[u8] = b"a small package";

/// A loopback HTTPS server with a certificate only [`trusting`] accepts.
pub(crate) struct Site {
    pub port: u16,
    pub certificate: CertificateDer<'static>,
    /// How many connections it took.
    pub asked: Arc<AtomicUsize>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Site {
    pub(crate) fn address(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.port)
    }

    pub(crate) fn rules(&self, private: bool) -> Rules {
        Rules {
            tls: Some(trusting(self.certificate.clone())),
            ..Rules::entry(private)
        }
    }

    pub(crate) async fn start() -> Self {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(vec!["localhost".into()]).unwrap();
        params
            .subject_alt_names
            .push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let cert = params.self_signed(&key).unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    continue;
                };
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&buffer[..read]),
                    }
                }
                let path = String::from_utf8_lossy(&request)
                    .split(' ')
                    .nth(1)
                    .unwrap_or_default()
                    .split('?')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let _ = stream.write_all(&answer(&path, port)).await;
                let _ = stream.shutdown().await;
            }
        });
        Self {
            port,
            certificate: cert.der().clone(),
            asked,
            server,
        }
    }
}

fn answer(path: &str, port: u16) -> Vec<u8> {
    let moved = |to: &str| {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n").into_bytes()
    };
    let file = |announced: usize, body: &[u8]| {
        let mut answer =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {announced}\r\n\r\n").into_bytes();
        answer.extend_from_slice(body);
        answer
    };
    match path {
        "/app.apk" => file(BODY.len(), BODY),
        "/moved" => moved("/app.apk"),
        "/again" => moved("/again"),
        "/plain" => moved("http://localhost/app.apk"),
        "/elsewhere" => moved(&format!("https://[::1]:{port}/app.apk")),
        "/short" => file(BODY.len() + 1, BODY),
        "/huge" => file(3 * 1024 * 1024 * 1024, b""),
        "/chunked" => {
            let mut answer = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
            answer.extend_from_slice(format!("{:x}\r\n", BODY.len()).as_bytes());
            answer.extend_from_slice(BODY);
            answer.extend_from_slice(b"\r\n0\r\n\r\n");
            answer
        }
        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
    }
}

async fn get(site: &Site, path: &str, sha256: Option<&str>) -> Result<Vec<u8>, Problem> {
    let file = fetch(
        &site.address(path),
        sha256,
        &site.rules(true),
        &CancellationToken::new(),
    )
    .await?;
    Ok(std::fs::read(file.path()).unwrap())
}

#[tokio::test]
async fn a_file_is_fetched_through_a_redirect_and_checked_against_its_digest() {
    let site = Site::start().await;
    let digest: String = ring::digest::digest(&ring::digest::SHA256, BODY)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    for path in ["/app.apk", "/moved", "/chunked", "/app.apk?token=a#part"] {
        assert_eq!(
            get(&site, path, Some(&digest)).await.unwrap(),
            BODY,
            "{path}"
        );
    }
    let other = "0".repeat(64);
    assert_eq!(
        get(&site, "/app.apk", Some(&other)).await,
        Err(Problem::Mismatch)
    );
}

#[tokio::test]
async fn a_download_that_is_not_what_it_says_leaves_nothing() {
    let site = Site::start().await;
    assert_eq!(get(&site, "/none", None).await, Err(Problem::Status(404)));
    assert_eq!(get(&site, "/plain", None).await, Err(Problem::Redirected));
    assert_eq!(get(&site, "/short", None).await, Err(Problem::Incomplete));
    assert_eq!(
        get(&site, "/huge", None).await,
        Err(Problem::TooLarge(MAX_ENTRY_BYTES))
    );
    for path in ["/app.apk", "/chunked"] {
        let small = Rules {
            limit: 4,
            ..site.rules(true)
        };
        let result = fetch(&site.address(path), None, &small, &CancellationToken::new()).await;
        assert_eq!(result.map(drop), Err(Problem::TooLarge(4)), "{path}");
    }
    let before = site.asked.load(Ordering::SeqCst);
    assert_eq!(get(&site, "/again", None).await, Err(Problem::Redirects));
    assert_eq!(
        site.asked.load(Ordering::SeqCst) - before,
        MAX_REDIRECTS + 1
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = fetch(&site.address("/app.apk"), None, &site.rules(true), &cancel).await;
    assert_eq!(result.map(drop), Err(Problem::Cancelled));
    // Without the certificate, nothing is sent to the server.
    let untrusted = Rules::entry(true);
    let result = fetch(
        &site.address("/app.apk"),
        None,
        &untrusted,
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(result.map(drop), Err(Problem::Certificate));
}

#[tokio::test]
async fn an_address_on_a_private_network_is_refused_before_it_is_connected_to() {
    let site = Site::start().await;
    let result = fetch(
        &site.address("/app.apk"),
        None,
        &site.rules(false),
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(result.map(drop), Err(Problem::Private));
    assert_eq!(site.asked.load(Ordering::SeqCst), 0);
    // The address of a redirect is checked as the first one is: here 127.0.0.1 counts as public
    // and ::1, where the server sends the client, does not.
    let rules = Rules {
        public: |address| address == IpAddr::V4(Ipv4Addr::LOCALHOST),
        ..site.rules(false)
    };
    let address = format!("https://127.0.0.1:{}/elsewhere", site.port);
    let result = fetch(&address, None, &rules, &CancellationToken::new()).await;
    assert_eq!(result.map(drop), Err(Problem::Private));
    assert_eq!(site.asked.load(Ordering::SeqCst), 1);
}

#[test]
fn only_an_https_address_without_a_name_in_it_is_taken() {
    check("https://example.com/app.apk", None).unwrap();
    check("https://[2001:db8::1]:8443/app.apk", Some(&"a".repeat(64))).unwrap();
    for address in [
        "http://example.com/app.apk",
        "ftp://example.com/app.apk",
        "file:///app.apk",
        "https://someone@example.com/app.apk",
        "https://someone:secret@example.com/app.apk",
        "example.com/app.apk",
        "/app.apk",
        "https://",
        "",
    ] {
        assert_eq!(check(address, None), Err(Problem::Address), "{address}");
    }
    let long = format!("https://example.com/{}", "a".repeat(MAX_ADDRESS));
    assert_eq!(check(&long, None), Err(Problem::Address));
    for digest in ["", "abc", &"g".repeat(64)] {
        assert_eq!(
            check("https://example.com/a", Some(digest)),
            Err(Problem::Digest)
        );
    }
}

#[test]
fn a_redirect_keeps_https_and_the_server_where_it_names_neither() {
    let first = Target::parse("https://example.com:8443/a/app.apk").unwrap();
    let to = |location| {
        first
            .redirected(location)
            .map(|target| (target.host, target.port, target.path))
    };
    assert_eq!(
        to("/b?key=1"),
        Ok(("example.com".into(), 8443, "/b?key=1".into()))
    );
    assert_eq!(
        to("//files.example.com/b"),
        Ok(("files.example.com".into(), 443, "/b".into()))
    );
    assert_eq!(to("http://example.com/b"), Err(Problem::Redirected));
}

#[test]
fn only_addresses_anybody_can_reach_are_public() {
    for address in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.1.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.31.0.1",
        "192.168.1.1",
        "192.0.2.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "fe80::1",
        "fc00::1",
        "ff02::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "64:ff9b::7f00:1",
        "64:ff9b:1::1",
        "2001::1",
        "2001:db8::1",
        "2002:7f00:1::1",
    ] {
        assert!(!public(address.parse().unwrap()), "{address}");
    }
    for address in [
        "8.8.8.8",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "2606:4700::1111",
    ] {
        assert!(public(address.parse().unwrap()), "{address}");
    }
}
