//! A DNS provider on loopback for the tests of publishing and of trials. It speaks both APIs over
//! TLS under the providers' own host names, with a certificate that only the tests trust.
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rcgen::{CertificateParams, DnType, KeyPair};
use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use super::Origin;
use super::dns::Dns;
use super::provider::{Reach, Record};

pub(super) const HOST: &str = "lab.example.test";
pub(super) const ZONE: &str = "example.test";
pub(super) const CHALLENGE: &str = "_acme-challenge.lab.example.test";
const TOKEN: &str = "sample-edit-token";
const ZONE_TOKEN: &str = "sample-zone-token";
/// Part of every error the provider sends. It must never be printed.
pub(super) const PRIVATE: &str = "private provider answer";

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Fault {
    Status(u16),
    /// Never answers, and did not do what was asked.
    LostBefore,
    /// Did what was asked and never answers.
    LostAfter,
    /// Answers with something that is not JSON.
    Garbled,
}

#[derive(Default)]
pub(super) struct Provider {
    pub(super) zones: Vec<String>,
    /// Name and record, the oldest first.
    pub(super) records: Vec<(String, Record)>,
    pub(super) ttl: HashMap<String, u64>,
    next: u32,
    /// For the requests of this method.
    pub(super) fault: Option<(Method, Fault)>,
    pub(super) calls: Vec<String>,
    /// Appears after the first look at the challenge, as if the client had left it.
    pub(super) leftover: Option<Record>,
    /// Loses every read after the first look at the challenge.
    pub(super) lose_after_look: bool,
    pub(super) drops_comments: bool,
    /// Appears together with the next record that is created.
    pub(super) rival: Option<Record>,
    pub(super) page: usize,
}

impl Provider {
    pub(super) fn add(&mut self, name: &str, kind: &str, value: &str) -> String {
        self.next += 1;
        let id = format!("record-{}", self.next);
        let record = Record {
            id: id.clone(),
            kind: kind.into(),
            value: value.into(),
            proxied: false,
            comment: String::new(),
        };
        self.records.push((name.into(), record));
        id
    }

    pub(super) fn at(&self, name: &str) -> Vec<Record> {
        let rows = self.records.iter().filter(|(owner, _)| owner == name);
        rows.map(|(_, record)| record.clone()).collect()
    }

    /// Creates, changes and deletes so far.
    pub(super) fn changes(&self) -> usize {
        let calls = self.calls.iter();
        calls.filter(|call| !call.starts_with("GET")).count()
    }

    fn look(&mut self, name: &str) {
        if name == CHALLENGE && self.lose_after_look {
            self.fault = Some((Method::GET, Fault::LostAfter));
        }
        if name == CHALLENGE
            && let Some(record) = self.leftover.take()
        {
            // Listed from the next look on.
            self.records.push((CHALLENGE.into(), record));
        }
    }

    fn write(&mut self, id: Option<&str>, name: String, body: &Value, value: &str) -> String {
        let id = match id {
            Some(id) => {
                self.records.retain(|(_, record)| record.id != id);
                id.to_owned()
            }
            None => {
                self.next += 1;
                format!("record-{}", self.next)
            }
        };
        self.ttl.insert(id.clone(), body["ttl"].as_u64().unwrap());
        let comment = body["comment"].as_str().unwrap();
        assert!(comment.len() <= 100, "Cloudflare's shortest limit");
        let record = Record {
            id: id.clone(),
            kind: body["type"].as_str().unwrap().into(),
            value: body[value].as_str().unwrap().into(),
            proxied: body["proxied"].as_bool().unwrap_or(false),
            comment: if self.drops_comments { "" } else { comment }.into(),
        };
        self.records.push((name.clone(), record));
        if let Some(rival) = self.rival.take() {
            self.records.push((name, rival));
        }
        id
    }

    fn answer(
        &mut self,
        method: &Method,
        path: &str,
        query: &HashMap<String, String>,
        bearer: &str,
        body: &Value,
    ) -> (u16, Value) {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let wanted = if path == "/client/v4/zones" {
            ZONE_TOKEN
        } else {
            TOKEN
        };
        if bearer != format!("Bearer {wanted}") {
            return (403, json!({"errors":[{"message":PRIVATE}]}));
        }
        let team = query.get("teamId").map(String::as_str);
        assert_eq!(team, (parts[0] != "client").then_some("team_fixture"));
        let page = self.page.max(1);
        match (method.as_str(), parts.as_slice()) {
            ("GET", ["client", "v4", "zones"]) => {
                let zones = self.zones.iter().filter(|zone| **zone == query["name"]);
                let rows: Vec<_> = zones
                    .map(|z| json!({"id":z.replace('.', "-"),"name":z}))
                    .collect();
                (200, json!({"success":true,"result":rows}))
            }
            ("GET", ["client", "v4", "zones", _, "dns_records"]) => {
                let all = self.at(&query["name"]);
                self.look(&query["name"]);
                let at: usize = query["page"].parse().unwrap();
                let rows: Vec<_> = all.iter().skip((at - 1) * page).take(page)
                    .map(|r| json!({"id":r.id,"type":r.kind,"name":query["name"],"content":r.value,
                        "proxied":r.proxied,"comment":(!r.comment.is_empty()).then_some(&r.comment)}))
                    .collect();
                (
                    200,
                    json!({"success":true,"result":rows,
                    "result_info":{"page":at,"total_pages":all.len().div_ceil(page)}}),
                )
            }
            ("POST", ["client", "v4", "zones", _, "dns_records"]) => {
                let name = body["name"].as_str().unwrap().to_owned();
                let id = self.write(None, name, body, "content");
                (200, json!({"success":true,"result":{"id":id}}))
            }
            ("PATCH", ["client", "v4", "zones", _, "dns_records", id]) => {
                let name = body["name"].as_str().unwrap().to_owned();
                self.write(Some(id), name, body, "content");
                (200, json!({"success":true,"result":{"id":id}}))
            }
            ("GET", ["v5", "domains", domain, "records"]) => {
                if *domain == "test" || !self.zones.iter().any(|zone| zone == domain) {
                    return (404, json!({"error":{"message":PRIVATE}}));
                }
                // The newest first; `until` counts down through them.
                let end = query
                    .get("until")
                    .map_or(self.records.len(), |u| u.parse().unwrap());
                let start = end.saturating_sub(page);
                let rows: Vec<_> = self.records[start..end].iter().rev().map(|(name, r)| {
                    let name = name.strip_suffix(domain).unwrap().trim_end_matches('.');
                    json!({"id":r.id,"name":name,"type":r.kind,"value":r.value,"comment":r.comment})
                }).collect();
                if query["limit"] != "1" {
                    self.look(CHALLENGE);
                }
                (
                    200,
                    json!({"records":rows,
                    "pagination":{"count":rows.len(),"next":(start > 0).then_some(start),"prev":null}}),
                )
            }
            ("POST", ["v2", "domains", domain, "records"]) => {
                let name = format!("{}.{domain}", body["name"].as_str().unwrap());
                let id = self.write(None, name, body, "value");
                (200, json!({"uid":id,"updated":1}))
            }
            ("PATCH", ["v1", "domains", "records", id]) => {
                let name = format!("{}.{ZONE}", body["name"].as_str().unwrap());
                self.write(Some(id), name, body, "value");
                (200, json!({"id":id}))
            }
            ("DELETE", [.., id]) => {
                let before = self.records.len();
                self.records.retain(|(_, record)| record.id != *id);
                if self.records.len() == before {
                    (404, json!({}))
                } else {
                    (200, json!({}))
                }
            }
            _ => panic!("unexpected {method} {path}"),
        }
    }
}

pub(super) struct Fake {
    provider: Arc<Mutex<Provider>>,
    lost: Arc<Notify>,
    pub(super) reach: Reach,
    /// Holds the tokens, the client and the DNS file, away from the hub's state folder.
    pub(super) tools: tempfile::TempDir,
    /// The hub's state folder.
    pub(super) state: tempfile::TempDir,
    pub(super) kind: &'static str,
    _server: tokio::task::JoinSet<()>,
}

pub(super) fn origin() -> Origin {
    Origin::parse("https://lab.example.test:8443").unwrap()
}

pub(super) fn write(path: &Path, bytes: impl AsRef<[u8]>, mode: u32) -> PathBuf {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    path.to_owned()
}

/// Writes a program that can be started at once. `cp` makes the file, because Linux refuses to run
/// one that is open for writing, and a program another test starts meanwhile would inherit it open
/// from this process.
pub(crate) fn write_program(path: &Path, text: impl AsRef<[u8]>, mode: u32) {
    let mut draft = path.as_os_str().to_owned();
    draft.push(".draft");
    fs::write(&draft, text).unwrap();
    fs::set_permissions(&draft, fs::Permissions::from_mode(mode)).unwrap();
    let copied = std::process::Command::new("cp")
        .arg("-p")
        .args([draft.as_os_str(), path.as_os_str()])
        .status()
        .unwrap();
    assert!(copied.success());
    fs::remove_file(draft).unwrap();
}

/// A certificate for the host from an issuer of this name, and its key.
pub(super) fn certificate(host: &str, issuer: &str) -> (String, String) {
    let mut params = CertificateParams::new(vec![host.to_owned()]).unwrap();
    params.distinguished_name.push(DnType::CommonName, issuer);
    let key = KeyPair::generate().unwrap();
    (params.self_signed(&key).unwrap().pem(), key.serialize_pem())
}

/// Stands in for lego: notes how it was called and copies the prepared certificate.
const CLIENT: &str = r#"#!/bin/sh
set -eu
root=$(dirname "$0")
if [ "$1" = "--version" ]; then
    if [ -e "$root/hang-version" ]; then echo $$ > "$root/started"; exec sleep 60; fi
    echo 'lego version 5.10.3 test'
    exit 0
fi
echo "$*" >> "$root/asked"
if [ -e "$root/hang-run" ]; then echo $$ > "$root/started"; exec sleep 60; fi
if [ -e "$root/fail-run" ]; then echo 'private provider answer' >&2; exit 1; fi
umask 077
mkdir -p "${10}/accounts" "${10}/certificates"
echo account > "${10}/accounts/account.key"
cp "$root/leaf.crt" "${10}/certificates/lab.example.test.crt"
cp "$root/leaf.key" "${10}/certificates/lab.example.test.key"
"#;

impl Fake {
    pub(super) async fn start(kind: &'static str) -> Self {
        let names = ["api.cloudflare.com".to_owned(), "api.vercel.com".to_owned()];
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(names.to_vec())
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let ring = Arc::new(rustls::crypto::ring::default_provider());
        let server = rustls::ServerConfig::builder_with_provider(ring.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::from_pem_slice(key.serialize_pem().as_bytes()).unwrap(),
            )
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(ring)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let provider = Arc::new(Mutex::new(Provider {
            zones: vec![ZONE.into()],
            page: 2,
            ..Default::default()
        }));
        let lost = Arc::new(Notify::new());
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(serve(
            listener,
            TlsAcceptor::from(Arc::new(server)),
            provider.clone(),
            lost.clone(),
        ));

        let tools = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let temporary = tools.path().join("temporary");
        fs::create_dir(&temporary).unwrap();
        let fake = Self {
            provider,
            lost,
            reach: Reach {
                address: Some(address),
                tls: Some(TlsConnector::from(Arc::new(client))),
                limit: Duration::from_secs(20),
                temporary,
            },
            tools,
            state,
            kind,
            _server: tasks,
        };
        write_program(&fake.tool("lego"), CLIENT, 0o700);
        write(&fake.tool("token"), TOKEN, 0o600);
        write(&fake.tool("zone"), ZONE_TOKEN, 0o600);
        let (leaf, key) = certificate(HOST, "(STAGING) Test Authority");
        write(&fake.tool("leaf.crt"), leaf, 0o600);
        write(&fake.tool("leaf.key"), key, 0o600);
        fake.configure(&[]);
        fake
    }

    pub(super) fn tool(&self, name: &str) -> PathBuf {
        self.tools.path().join(name)
    }

    /// The canonical state folder, as the commands use it.
    pub(super) fn dir(&self) -> PathBuf {
        self.state.path().canonicalize().unwrap()
    }

    pub(super) fn configure(&self, extra: &[(&str, Value)]) -> PathBuf {
        let mut row = json!({"lego":self.tool("lego"),"email":"team@example.test",
            "provider":self.kind,"token_file":self.tool("token"),"accept_terms":true});
        if self.kind == "cloudflare" {
            row["zone_token_file"] = json!(self.tool("zone"));
        } else {
            row["team_id"] = json!("team_fixture");
        }
        for (name, value) in extra {
            row[*name] = value.clone();
        }
        write(&self.tool("dns.json"), row.to_string(), 0o600)
    }

    pub(super) fn dns(&self) -> Dns {
        Dns::read(&self.tool("dns.json"), &origin()).unwrap()
    }

    pub(super) fn provider(&self) -> MutexGuard<'_, Provider> {
        self.provider.lock().unwrap()
    }

    pub(super) fn fail(&self, method: Method, fault: Fault) {
        self.provider().fault = Some((method, fault));
    }

    pub(super) fn recover(&self) {
        self.provider().fault = None;
    }

    /// Runs `work` until the provider loses a request, and ends it there as a killed process
    /// would end.
    pub(super) async fn kill_when_lost<T>(&self, work: impl Future<Output = T>) {
        tokio::select! {
            _ = work => panic!("finished without losing a request"),
            () = self.lost.notified() => {}
        }
    }

    /// Every file below the state folder with its mode and bytes.
    pub(super) fn snapshot(&self) -> Vec<(PathBuf, u32, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.dir()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                let meta = entry.metadata().unwrap();
                let bytes = if meta.is_dir() {
                    folders.push(path.clone());
                    Vec::new()
                } else {
                    fs::read(&path).unwrap()
                };
                found.push((path, meta.permissions().mode(), bytes));
            }
        }
        found.sort();
        found
    }
}

async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    provider: Arc<Mutex<Provider>>,
    lost: Arc<Notify>,
) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let (tls, provider, lost) = (tls.clone(), provider.clone(), lost.clone());
        tokio::spawn(async move {
            let Ok(stream) = tls.accept(socket).await else {
                return;
            };
            let service = service_fn(move |request| {
                let (provider, lost) = (provider.clone(), lost.clone());
                async move { Ok::<_, std::convert::Infallible>(handle(request, &provider, &lost).await) }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

async fn handle(
    request: Request<Incoming>,
    provider: &Mutex<Provider>,
    lost: &Notify,
) -> Response<Full<Bytes>> {
    let (head, body) = request.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let query = form_urlencoded::parse(head.uri.query().unwrap_or_default().as_bytes())
        .into_owned()
        .collect();
    let bearer = head.headers["authorization"].to_str().unwrap();
    let path = head.uri.path();
    let (fault, status, value) = {
        let mut provider = provider.lock().unwrap();
        provider.calls.push(format!("{} {path}", head.method));
        let fault = provider
            .fault
            .clone()
            .filter(|(method, _)| *method == head.method)
            .map(|(_, fault)| fault);
        match fault {
            None | Some(Fault::LostAfter | Fault::Garbled) => {
                let (status, value) = provider.answer(&head.method, path, &query, bearer, &body);
                (fault, status, value)
            }
            Some(Fault::Status(status)) => (fault, status, json!({"message":PRIVATE})),
            Some(Fault::LostBefore) => (fault, 200, Value::Null),
        }
    };
    let text = match fault {
        Some(Fault::LostBefore | Fault::LostAfter) => {
            lost.notify_one();
            std::future::pending::<()>().await;
            unreachable!()
        }
        Some(Fault::Garbled) => format!("<html>{PRIVATE}"),
        _ => value.to_string(),
    };
    let mut response = Response::new(Full::from(text));
    *response.status_mut() = StatusCode::from_u16(status).unwrap();
    response
}
