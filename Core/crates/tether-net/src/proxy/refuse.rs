//! Failing a connection that arrives while the device is offline for every host.
//!
//! Resetting such a connection before reading anything would leave the network log empty, and
//! the developer could not see what the app tried to reach. So the proxy reads just the start
//! of what the client sends, records the attempt as a failed request, then resets the
//! connection the way a missing network would.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::Uri;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::forward::bare_host;
use super::shape::Socket;
use super::tunnel::insert_tunnel;
use crate::conditions::{Conditions, Refusal};
use crate::device::DeviceState;
use crate::engine::Inner;
use crate::model::{Header, Request, RequestKind, RequestState};

/// How long to wait for the client to say what it wants. Clients send their request as soon as
/// they connect, so this only bounds the wait for one that never does.
const HEAD_TIMEOUT: Duration = Duration::from_millis(250);
/// The most of a request's start that is read: enough for any ordinary head, and a limit on
/// what a client can make the proxy hold.
const MAX_HEAD: usize = 16 * 1024;

/// Records what `stream`'s client tried to reach, then resets the connection. Request bodies
/// are not read.
pub(crate) async fn refuse_offline(
    inner: Arc<Inner>,
    device: Arc<DeviceState>,
    conditions: Arc<Conditions>,
    mut stream: TcpStream,
) {
    let head = timeout(HEAD_TIMEOUT, read_head(&mut stream))
        .await
        .unwrap_or_default();
    if let Some(attempt) = Attempt::parse(&head) {
        device.saw_traffic();
        let state = RequestState::Failed(Refusal::Offline.reason(&conditions));
        // Nothing was waited for, so there is no latency to report.
        let note = conditions.note(Duration::ZERO);
        match attempt {
            Attempt::Tunnel { host, port } => {
                let id = insert_tunnel(&inner.store, &device.id, &host, port, state);
                inner.store.update(id, |r| r.conditions = Some(note));
            }
            Attempt::Http {
                method,
                url,
                host,
                version,
                headers,
            } => {
                let now = SystemTime::now();
                inner.store.insert(Request {
                    id: 0,
                    device_id: device.id.clone(),
                    kind: RequestKind::Http,
                    state,
                    method,
                    url,
                    host,
                    http_version: version,
                    request_headers: headers,
                    request_body_size: 0,
                    status: None,
                    response_headers: Vec::new(),
                    response_body_size: 0,
                    started_at: now,
                    responded_at: None,
                    finished_at: Some(now),
                    conditions: Some(note),
                });
            }
        }
    }
    stream.reset_on_close();
}

/// Reads until the end of the request head, the limit, or the client stops sending. What was
/// read so far is returned even when the head is incomplete.
async fn read_head(stream: &mut TcpStream) -> Vec<u8> {
    let mut head = Vec::new();
    let mut chunk = [0u8; 2048];
    while head.len() < MAX_HEAD && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&chunk[..n]),
        }
    }
    head
}

/// What a client's first request was trying to do.
#[derive(Debug, PartialEq)]
enum Attempt {
    Tunnel {
        host: String,
        port: u16,
    },
    Http {
        method: String,
        url: String,
        host: String,
        version: Option<String>,
        headers: Vec<Header>,
    },
}

impl Attempt {
    /// Reads a request head. Requests to the proxy itself (no host in the address) are not
    /// attempts to reach anything, so they give None, as does anything that is not HTTP.
    fn parse(head: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(head);
        let mut lines = text.split("\r\n");
        let mut parts = lines.next()?.split(' ');
        let method = parts.next()?;
        let target = parts.next()?;
        let version = match parts.next() {
            Some(v @ ("HTTP/1.0" | "HTTP/1.1")) => Some(v.to_owned()),
            _ => None,
        };
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        if method == "CONNECT" {
            let authority = target.parse::<http::uri::Authority>().ok()?;
            return Some(Self::Tunnel {
                host: bare_host(authority.as_str()),
                port: authority.port_u16().unwrap_or(443),
            });
        }
        let uri = target.parse::<Uri>().ok()?;
        let authority = uri.authority()?;
        let scheme = match uri.scheme_str()? {
            "http" => "http",
            "https" => "https",
            _ => return None,
        };
        let path = uri.path_and_query().map_or("/", |p| p.as_str());
        let path = if path.starts_with('/') || path == "*" {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let headers = lines
            .take_while(|line| !line.is_empty())
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some(Header::new(name.trim(), value.trim()))
            })
            .collect();
        Some(Self::Http {
            method: method.to_owned(),
            url: format!("{scheme}://{authority}{path}"),
            host: bare_host(authority.as_str()),
            version,
            headers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connect_line_names_host_and_port() {
        assert_eq!(
            Attempt::parse(b"CONNECT Api.Example.com:8443 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(Attempt::Tunnel {
                host: "api.example.com".into(),
                port: 8443
            })
        );
        assert_eq!(
            Attempt::parse(b"CONNECT [::1] HTTP/1.1\r\n\r\n"),
            Some(Attempt::Tunnel {
                host: "::1".into(),
                port: 443
            })
        );
    }

    #[test]
    fn a_proxy_request_gives_its_address_and_headers() {
        let Some(Attempt::Http {
            method,
            url,
            host,
            headers,
            ..
        }) = Attempt::parse(
            b"GET http://example.com/a?b=1 HTTP/1.1\r\nHost: example.com\r\nAccept: */*\r\n\r\n",
        )
        else {
            panic!("not parsed");
        };
        assert_eq!(method, "GET");
        assert_eq!(url, "http://example.com/a?b=1");
        assert_eq!(host, "example.com");
        assert_eq!(headers.len(), 2);
        assert_eq!(headers[1].name, "Accept");
    }

    #[test]
    fn requests_to_the_proxy_itself_and_noise_are_not_attempts() {
        assert_eq!(
            Attempt::parse(b"GET /setup HTTP/1.1\r\nHost: x\r\n\r\n"),
            None
        );
        assert_eq!(Attempt::parse(b"\x16\x03\x01 binary"), None);
        assert_eq!(Attempt::parse(b""), None);
    }
}
