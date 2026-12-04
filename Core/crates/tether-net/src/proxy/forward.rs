//! Forwarding one request to its server and recording the exchange.

use std::sync::Arc;
use std::time::SystemTime;

use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Response, StatusCode, Uri, Version};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;

use super::body::{ProxyBody, RecordingBody, empty, full};
use super::io::splice;
use super::upstream::{Sender, Upstream};
use super::{Conn, Dropped};
use crate::model::{BodyPart, Header, Request, RequestKind, RequestState};

/// Headers that belong to one connection, never forwarded (RFC 9110 section 7.6.1).
const HOP_BY_HOP: &[&str] = &[
    "connection",
    "proxy-connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "transfer-encoding",
    "upgrade",
];

pub(crate) fn version_name(version: Version) -> Option<String> {
    match version {
        Version::HTTP_09 => Some("HTTP/0.9".into()),
        Version::HTTP_10 => Some("HTTP/1.0".into()),
        Version::HTTP_11 => Some("HTTP/1.1".into()),
        Version::HTTP_2 => Some("HTTP/2".into()),
        Version::HTTP_3 => Some("HTTP/3".into()),
        _ => None,
    }
}

pub(crate) fn header_list(headers: &HeaderMap) -> Vec<Header> {
    headers
        .iter()
        .map(|(name, value)| {
            Header::new(
                name.as_str(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

fn has_token(headers: &HeaderMap, name: HeaderName, token: &str) -> bool {
    headers.get_all(name).iter().any(|v| {
        v.to_str()
            .unwrap_or("")
            .split(',')
            .any(|t| t.trim().eq_ignore_ascii_case(token))
    })
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    has_token(headers, header::CONNECTION, "upgrade")
        && has_token(headers, header::UPGRADE, "websocket")
}

/// Removes hop-by-hop headers, including any named in Connection. A WebSocket handshake keeps
/// Connection and Upgrade. `te: trailers` is kept: it is how gRPC asks for trailers.
fn strip_hop_by_hop(headers: &mut HeaderMap, keep_upgrade: bool) {
    let listed: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .flat_map(|v| v.to_str().unwrap_or("").split(','))
        .filter_map(|t| HeaderName::from_bytes(t.trim().as_bytes()).ok())
        .collect();
    let wants_trailers = has_token(headers, header::TE, "trailers");
    for name in listed {
        if keep_upgrade && name == header::UPGRADE {
            continue;
        }
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        if keep_upgrade && (*name == "connection" || *name == "upgrade") {
            continue;
        }
        headers.remove(*name);
    }
    if keep_upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    }
    if wants_trailers {
        headers.insert(header::TE, HeaderValue::from_static("trailers"));
    }
}

/// A host without brackets or port, lowercase.
pub(crate) fn bare_host(authority: &str) -> String {
    let host = match authority.parse::<http::uri::Authority>() {
        Ok(a) => a.host().to_owned(),
        Err(_) => authority.to_owned(),
    };
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

/// A plain-text response from the proxy itself.
pub(crate) fn text_response(status: StatusCode, text: &str) -> Response<ProxyBody> {
    let mut response = Response::new(full(format!("{text}\n")));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

fn describe_send_error(e: &hyper::Error) -> String {
    if e.is_incomplete_message() || e.is_canceled() || e.is_closed() {
        "The server closed the connection before answering.".into()
    } else if e.is_timeout() {
        "The server took too long to answer.".into()
    } else if e.is_user() || e.is_body_write_aborted() {
        "The device stopped sending the request before it finished.".into()
    } else if e.is_parse() {
        "The server's answer was not valid HTTP.".into()
    } else {
        format!("The request to the server failed: {e}.")
    }
}

/// Forwards `req` through `upstream` and returns the response to send back to the client.
/// `scheme` is "http" or "https"; `default_authority` names the server when the request does
/// not (no Host header and no authority in its URI). Fails with [`Dropped`] when network
/// conditions fail the request; the connection is then reset.
pub(crate) async fn forward(
    conn: &Conn,
    mut req: http::Request<Incoming>,
    scheme: &'static str,
    upstream: Arc<Upstream>,
    default_authority: &str,
) -> Result<Response<ProxyBody>, Dropped> {
    if req.method() == Method::CONNECT {
        return Ok(text_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "Tether can't open a tunnel inside a tunnel.",
        ));
    }
    let store = &conn.inner.store;
    let authority = req
        .uri()
        .authority()
        .map(|a| a.as_str().to_owned())
        .or_else(|| {
            req.headers()
                .get(header::HOST)
                .and_then(|h| h.to_str().ok())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| default_authority.to_owned());
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "/".into());
    let path = if path.starts_with('/') || path == "*" {
        path
    } else {
        format!("/{path}")
    };
    let websocket = req.version() <= Version::HTTP_11 && is_websocket_upgrade(req.headers());
    let shown_scheme = match (websocket, scheme) {
        (true, "https") => "wss",
        (true, _) => "ws",
        (false, s) => s,
    };
    let client_version = req.version();
    let host = bare_host(&authority);
    let conditions = conn.device.shaper.for_host(&host);
    let id = store.insert(Request {
        id: 0,
        device_id: conn.device.id.clone(),
        kind: if websocket {
            RequestKind::WebSocket
        } else {
            RequestKind::Http
        },
        state: RequestState::Pending,
        method: req.method().as_str().to_owned(),
        url: format!("{shown_scheme}://{authority}{path}"),
        host,
        http_version: version_name(client_version),
        request_headers: header_list(req.headers()),
        request_body_size: 0,
        status: None,
        response_headers: Vec::new(),
        response_body_size: 0,
        started_at: SystemTime::now(),
        responded_at: None,
        finished_at: None,
        conditions: conditions.as_ref().map(|c| c.note(c.latency)),
    });
    let fail = |reason: String| {
        store.update(id, |r| {
            r.state = RequestState::Failed(reason.clone());
            r.finished_at = Some(SystemTime::now());
        });
        Ok(text_response(StatusCode::BAD_GATEWAY, &reason))
    };
    if let Some(conditions) = &conditions {
        if let Some(refusal) = conn.device.shaper.refusal(conditions) {
            store.update(id, |r| {
                r.state = RequestState::Failed(refusal.reason(conditions));
                r.finished_at = Some(SystemTime::now());
            });
            conn.shape.reset();
            return Err(Dropped);
        }
        // Latency is added once per request, before it leaves for the server, so it shows in
        // the request's timings the way a slow round trip would.
        if !conditions.latency.is_zero() {
            tokio::time::sleep(conditions.latency).await;
        }
    }

    let client_upgrade = websocket.then(|| hyper::upgrade::on(&mut req));
    let (mut parts, body) = req.into_parts();
    strip_hop_by_hop(&mut parts.headers, websocket);
    // The proxy already answered any 100-continue; the server gets the body straight away.
    parts.headers.remove(header::EXPECT);

    let sender = match upstream.take().await {
        Ok(sender) => sender,
        Err(reason) => return fail(reason),
    };
    match &sender {
        Sender::Http1(_) => {
            parts.uri = Uri::try_from(path.as_str()).unwrap_or_else(|_| Uri::from_static("/"));
            if parts.version == Version::HTTP_2 {
                parts.version = Version::HTTP_11;
            }
            if !parts.headers.contains_key(header::HOST)
                && let Ok(value) = HeaderValue::from_str(&authority)
            {
                parts.headers.insert(header::HOST, value);
            }
        }
        Sender::Http2(_) => {
            let uri = Uri::builder()
                .scheme(scheme)
                .authority(authority.as_str())
                .path_and_query(path.as_str())
                .build();
            match uri {
                Ok(uri) => parts.uri = uri,
                Err(_) => return fail(format!("\"{authority}{path}\" is not a valid address.")),
            }
            parts.version = Version::HTTP_2;
            parts.headers.remove(header::HOST);
        }
    }
    let body = RecordingBody::new(body, Arc::clone(store), id, BodyPart::Request).boxed();
    let upstream_req = http::Request::from_parts(parts, body);

    let result = match sender {
        Sender::Http1(mut s) => {
            let response = s.send_request(upstream_req).await;
            if matches!(&response, Ok(r) if r.status() != StatusCode::SWITCHING_PROTOCOLS) {
                upstream.give_back(Sender::Http1(s)).await;
            }
            response
        }
        Sender::Http2(mut s) => s.send_request(upstream_req).await,
    };
    let mut response = match result {
        Ok(response) => response,
        Err(e) => return fail(describe_send_error(&e)),
    };

    let status = response.status();
    let server_upgrade =
        (status == StatusCode::SWITCHING_PROTOCOLS).then(|| hyper::upgrade::on(&mut response));
    store.update(id, |r| {
        r.status = Some(status.as_u16());
        r.response_headers = header_list(response.headers());
        r.responded_at = Some(SystemTime::now());
        r.state = RequestState::Receiving;
    });
    let (mut parts, body) = response.into_parts();
    parts.version = client_version;

    if let Some(server_upgrade) = server_upgrade {
        let Some(client_upgrade) = client_upgrade else {
            return fail("The server switched protocols, which Tether can't follow.".into());
        };
        strip_hop_by_hop(&mut parts.headers, true);
        let store = Arc::clone(store);
        let token = conn.token.clone();
        tokio::spawn(async move {
            let spliced = async {
                let (client, server) = tokio::try_join!(client_upgrade, server_upgrade)?;
                Ok::<_, hyper::Error>(splice(TokioIo::new(client), TokioIo::new(server)).await)
            };
            let outcome = tokio::select! {
                _ = token.cancelled() => Err("Capture stopped.".to_owned()),
                r = spliced => r.map_err(|e| format!("The WebSocket connection failed: {e}.")),
            };
            store.update(id, |r| {
                match outcome {
                    Ok((up, down)) => {
                        r.request_body_size = up;
                        r.response_body_size = down;
                        r.state = RequestState::Completed;
                    }
                    Err(reason) => r.state = RequestState::Failed(reason),
                }
                r.finished_at = Some(SystemTime::now());
            });
        });
        drop(body);
        return Ok(Response::from_parts(parts, empty()));
    }

    strip_hop_by_hop(&mut parts.headers, false);
    let body =
        RecordingBody::response(body, Arc::clone(store), id, Arc::clone(&conn.shape)).boxed();
    Ok(Response::from_parts(parts, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hop_by_hop_headers_are_removed() {
        let mut h = HeaderMap::new();
        h.insert(
            "connection",
            HeaderValue::from_static("keep-alive, x-secret"),
        );
        h.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        h.insert("x-secret", HeaderValue::from_static("1"));
        h.insert("proxy-authorization", HeaderValue::from_static("Basic x"));
        h.insert("transfer-encoding", HeaderValue::from_static("chunked"));
        h.insert("te", HeaderValue::from_static("trailers, deflate"));
        h.insert("trailer", HeaderValue::from_static("grpc-status"));
        h.insert("content-type", HeaderValue::from_static("text/plain"));
        strip_hop_by_hop(&mut h, false);
        let mut names: Vec<&str> = h.keys().map(|k| k.as_str()).collect();
        names.sort();
        assert_eq!(names, ["content-type", "te", "trailer"]);
        assert_eq!(h["te"], "trailers");
    }

    #[test]
    fn websocket_handshake_keeps_upgrade() {
        let mut h = HeaderMap::new();
        h.insert("connection", HeaderValue::from_static("Upgrade"));
        h.insert("upgrade", HeaderValue::from_static("websocket"));
        h.insert("sec-websocket-key", HeaderValue::from_static("abc"));
        assert!(is_websocket_upgrade(&h));
        strip_hop_by_hop(&mut h, true);
        assert_eq!(h["upgrade"], "websocket");
        assert_eq!(h["connection"], "upgrade");
        assert_eq!(h["sec-websocket-key"], "abc");
    }

    #[test]
    fn bare_host_strips_port_and_brackets() {
        assert_eq!(bare_host("Example.com:8443"), "example.com");
        assert_eq!(bare_host("[::1]:80"), "::1");
        assert_eq!(bare_host("10.0.0.1"), "10.0.0.1");
    }
}
