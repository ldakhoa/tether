//! The hub's HTTP surface.
//!
//! | Route | Who | What |
//! | --- | --- | --- |
//! | `GET /healthz` | anyone | `ok` |
//! | `GET /`, `GET /join` | anyone | the fleet page (the join link is `/join#<secret>`) |
//! | `GET /fleet.js`, `GET /fleet.css` | anyone | the fleet page's script and style |
//! | `POST /api/join` | anyone with an invite | `{"secret"}` → a session cookie |
//! | `POST /api/leave` | a member | ends the session |
//! | `GET /api/fleet` | a member | the Macs and their devices |
//! | `POST /api/hosts/<id>/pairing` | a member | `{"browser"}` → `{"code"}` from that Mac |
//! | `GET /h/<id>/…` | a member | Mac `<id>`'s own page, `/ws` included |
//! | `GET /hub/v1/control` | a Mac (bearer token) | the control channel |
//! | `GET /hub/v1/circuits/<id>` | a Mac (bearer token) | one circuit |
//!
//! Everything but `/healthz` and the two Mac endpoints (which browsers cannot authenticate to)
//! checks `Host`; WebSocket upgrades and every `POST` check `Origin` (see [`crate::origin`]).

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::json;
use tether_hub_link::WsByteStream;
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CONTROL_PATH, MAX_CIRCUIT_CHUNK, websocket_config,
};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::fleet::{CircuitError, Member, SESSION_LIFETIME, Shared};
use crate::{control, page};

pub type Body = UnsyncBoxBody<Bytes, hyper::Error>;

/// How long a Mac has to answer a proxied request with its head.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest body the hub's own API reads.
const MAX_API_BODY: usize = 4 * 1024;

/// The policy of the hub's own pages and answers.
const HUB_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Request headers passed on to a Mac's page server; every other header, cookies and
/// `Authorization` among them, stays at the hub.
const FORWARDED_HEADERS: [HeaderName; 14] = [
    header::ACCEPT,
    header::ACCEPT_ENCODING,
    header::ACCEPT_LANGUAGE,
    header::CACHE_CONTROL,
    header::PRAGMA,
    header::IF_NONE_MATCH,
    header::IF_MODIFIED_SINCE,
    header::IF_RANGE,
    header::RANGE,
    header::USER_AGENT,
    header::SEC_WEBSOCKET_KEY,
    header::SEC_WEBSOCKET_VERSION,
    header::SEC_WEBSOCKET_PROTOCOL,
    header::SEC_WEBSOCKET_EXTENSIONS,
];

/// Response headers a Mac's answer may not set on the hub's origin, or that belong to one hop.
const DROPPED_RESPONSE_HEADERS: [HeaderName; 7] = [
    header::SET_COOKIE,
    header::CONNECTION,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
    header::PROXY_AUTHENTICATE,
    header::TRAILER,
    header::STRICT_TRANSPORT_SECURITY,
];

pub fn full(data: impl Into<Bytes>) -> Body {
    Full::new(data.into())
        .map_err(|never: Infallible| match never {})
        .boxed_unsync()
}

/// Adds the headers every answer of the hub's own carries.
fn secure(shared: &Shared, mut response: Response<Body>) -> Response<Body> {
    let headers = response.headers_mut();
    let fixed = [
        (header::CONTENT_SECURITY_POLICY, HUB_POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ];
    for (name, value) in fixed {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    if shared.policy.secure_cookies() {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    response
}

fn json_response(shared: &Shared, status: StatusCode, value: serde_json::Value) -> Response<Body> {
    let mut response = Response::new(full(value.to_string()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    secure(shared, response)
}

fn error(shared: &Shared, status: StatusCode, sentence: &str) -> Response<Body> {
    json_response(shared, status, json!({ "error": sentence }))
}

fn header_text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = header_text(headers, &header::AUTHORIZATION)?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// The `Sec-WebSocket-Accept` for a valid upgrade request, else None.
fn websocket_accept(headers: &HeaderMap) -> Option<String> {
    let upgrade = headers
        .get_all(header::UPGRADE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case("websocket"));
    let version = header_text(headers, &header::SEC_WEBSOCKET_VERSION) == Some("13");
    let key = header_text(headers, &header::SEC_WEBSOCKET_KEY)?;
    (upgrade && version).then(|| derive_accept_key(key.as_bytes()))
}

fn switching(accept: String) -> Response<Body> {
    let mut response = Response::new(full(Bytes::new()));
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = response.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(accept) = HeaderValue::from_str(&accept) {
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    }
    response
}

/// The value of the session cookie, if the request carries exactly one.
fn session_cookie(shared: &Shared, headers: &HeaderMap) -> Option<String> {
    let name = shared.policy.cookie_name();
    let mut found = None;
    for value in headers.get_all(header::COOKIE) {
        for pair in value.to_str().ok()?.split(';') {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == name
            {
                if found.is_some() {
                    return None;
                }
                found = Some(value.to_owned());
            }
        }
    }
    found
}

fn member(shared: &Shared, headers: &HeaderMap) -> Option<Member> {
    shared.member(&session_cookie(shared, headers)?)
}

fn session_set_cookie(shared: &Shared, value: &str, max_age: u64) -> HeaderValue {
    let secure = if shared.policy.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
        shared.policy.cookie_name()
    ))
    .expect("cookie values are ASCII")
}

/// Whether a path below `/h/<id>/` is one to pass on: no empty, `.` or `..` segments, no
/// encoded slashes, backslashes, percent signs or control characters.
fn safe_path(path: &str) -> bool {
    if path.contains("//")
        || path
            .bytes()
            .any(|byte| byte < 0x21 || byte == 0x7f || byte == b'\\')
    {
        return false;
    }
    let lowered = path.to_ascii_lowercase();
    if ["%2f", "%5c", "%25", "%00"]
        .iter()
        .any(|bad| lowered.contains(bad))
    {
        return false;
    }
    !path.split('/').any(|segment| {
        matches!(
            segment.to_ascii_lowercase().as_str(),
            "." | ".." | "%2e" | "%2e%2e" | ".%2e" | "%2e."
        )
    })
}

/// Answers one request.
pub async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let path = request.uri().path().to_owned();
    if path == "/healthz" {
        return Ok(secure(&shared, Response::new(full("ok\n"))));
    }
    if path == CONTROL_PATH {
        return Ok(host_endpoint(shared, request, None));
    }
    if let Some(circuit) = path.strip_prefix(CIRCUIT_PATH_PREFIX) {
        let circuit = circuit.to_owned();
        return Ok(host_endpoint(shared, request, Some(circuit)));
    }

    let host_allowed = header_text(request.headers(), &header::HOST)
        .is_some_and(|host| shared.policy.host_allowed(host));
    if !host_allowed {
        return Ok(error(
            &shared,
            StatusCode::MISDIRECTED_REQUEST,
            "This hub does not answer to that host name.",
        ));
    }
    // Every request that changes something must come from the hub's own pages.
    if request.method() == Method::POST && !same_origin(&shared, request.headers()) {
        return Ok(error(
            &shared,
            StatusCode::FORBIDDEN,
            "This request must come from the hub's own page.",
        ));
    }

    let method = request.method().clone();
    let response = match (method.clone(), path.as_str()) {
        (Method::GET | Method::HEAD, "/" | "/join") => secure(&shared, page::html()),
        (Method::GET | Method::HEAD, "/fleet.js") => secure(&shared, page::script()),
        (Method::GET | Method::HEAD, "/fleet.css") => secure(&shared, page::style()),
        (Method::GET | Method::HEAD, "/favicon.ico") => {
            let mut response = Response::new(full(Bytes::new()));
            *response.status_mut() = StatusCode::NO_CONTENT;
            secure(&shared, response)
        }
        (Method::POST, "/api/join") => join(&shared, request).await,
        (Method::POST, "/api/leave") => leave(&shared, request.headers()),
        (Method::GET, "/api/fleet") => fleet(&shared, request.headers()),
        (Method::POST, path) if path.starts_with("/api/hosts/") => {
            match path
                .strip_prefix("/api/hosts/")
                .and_then(|rest| rest.strip_suffix("/pairing"))
            {
                Some(id) => {
                    let id = id.to_owned();
                    pairing(&shared, request, &id).await
                }
                None => error(&shared, StatusCode::NOT_FOUND, "Nothing here."),
            }
        }
        (_, path) if path.starts_with("/h/") => {
            let rest = &path["/h/".len()..];
            match rest.split_once('/') {
                None => {
                    // `/h/<id>`: the page's relative addresses need the trailing slash.
                    let query = request
                        .uri()
                        .query()
                        .map(|query| format!("?{query}"))
                        .unwrap_or_default();
                    let mut response = Response::new(full(Bytes::new()));
                    *response.status_mut() = StatusCode::PERMANENT_REDIRECT;
                    if let Ok(location) = HeaderValue::from_str(&format!("/h/{rest}/{query}")) {
                        response.headers_mut().insert(header::LOCATION, location);
                    }
                    secure(&shared, response)
                }
                Some((id, below)) => {
                    let (id, below) = (id.to_owned(), below.to_owned());
                    proxy(&shared, request, &id, &below).await
                }
            }
        }
        (Method::GET | Method::HEAD, _) | (Method::POST, _) => {
            error(&shared, StatusCode::NOT_FOUND, "Nothing here.")
        }
        _ => error(
            &shared,
            StatusCode::METHOD_NOT_ALLOWED,
            "The hub does not take this method.",
        ),
    };
    Ok(response)
}

fn same_origin(shared: &Shared, headers: &HeaderMap) -> bool {
    match (
        header_text(headers, &header::ORIGIN),
        header_text(headers, &header::HOST),
    ) {
        (Some(origin), Some(host)) => shared.policy.origin_allowed(origin, host),
        _ => false,
    }
}

/// `/hub/v1/control` and `/hub/v1/circuits/<id>`.
fn host_endpoint(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    circuit: Option<String>,
) -> Response<Body> {
    let Some(record) = bearer(request.headers()).and_then(|token| shared.authenticate_host(token))
    else {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "The hub does not know this Mac's token. Ask whoever runs the hub for a new one.",
        );
    };
    let Some(accept) = websocket_accept(request.headers()) else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "This address takes a WebSocket.",
        );
    };
    match circuit {
        None => {
            let worker = shared.clone();
            tokio::spawn(async move {
                if let Ok(upgraded) = hyper::upgrade::on(request).await {
                    let socket = WebSocketStream::from_raw_socket(
                        TokioIo::new(upgraded),
                        Role::Server,
                        Some(websocket_config()),
                    )
                    .await;
                    control::run(worker, record, socket).await;
                }
            });
        }
        Some(circuit) => {
            let deliver = match shared.claim_circuit(&circuit, &record.id) {
                Ok(deliver) => deliver,
                Err(_) => return error(&shared, StatusCode::NOT_FOUND, "No such circuit."),
            };
            tokio::spawn(async move {
                if let Ok(upgraded) = hyper::upgrade::on(request).await {
                    let socket = WebSocketStream::from_raw_socket(
                        TokioIo::new(upgraded),
                        Role::Server,
                        Some(websocket_config()),
                    )
                    .await;
                    let _ = deliver.send(socket);
                }
            });
        }
    }
    switching(accept)
}

async fn read_json(request: Request<Incoming>) -> Option<serde_json::Value> {
    let body = Limited::new(request.into_body(), MAX_API_BODY).collect();
    let body = tokio::time::timeout(Duration::from_secs(10), body)
        .await
        .ok()?
        .ok()?
        .to_bytes();
    if body.is_empty() {
        return Some(json!({}));
    }
    serde_json::from_slice(&body).ok()
}

async fn join(shared: &Shared, request: Request<Incoming>) -> Response<Body> {
    let secret = read_json(request)
        .await
        .and_then(|body| body.get("secret")?.as_str().map(str::to_owned));
    let Some((cookie, name)) = secret.and_then(|secret| shared.join(&secret)) else {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "This invite link is not valid (any more). Ask whoever runs the hub for a new one.",
        );
    };
    crate::log(&format!("a member joined with the invite for {name}"));
    let mut response = json_response(shared, StatusCode::OK, json!({ "member": name }));
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_set_cookie(shared, &cookie, SESSION_LIFETIME.as_secs()),
    );
    response
}

fn leave(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    if let Some(cookie) = session_cookie(shared, headers) {
        shared.leave(&cookie);
    }
    let mut response = json_response(shared, StatusCode::OK, json!({}));
    response
        .headers_mut()
        .insert(header::SET_COOKIE, session_set_cookie(shared, "", 0));
    response
}

fn not_member(shared: &Shared) -> Response<Body> {
    error(
        shared,
        StatusCode::UNAUTHORIZED,
        "Open the invite link you were given to join this fleet.",
    )
}

fn fleet(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    let Some(member) = member(shared, headers) else {
        return not_member(shared);
    };
    json_response(
        shared,
        StatusCode::OK,
        json!({ "member": member.name, "hosts": shared.listing() }),
    )
}

async fn pairing(shared: &Shared, request: Request<Incoming>, id: &str) -> Response<Body> {
    let Some(member) = member(shared, request.headers()) else {
        return not_member(shared);
    };
    let browser = read_json(request)
        .await
        .and_then(|body| body.get("browser")?.as_str().map(str::to_owned))
        .unwrap_or_default();
    let browser: String = browser
        .chars()
        .filter(|character| !character.is_control())
        .take(60)
        .collect();
    let requester = if browser.trim().is_empty() {
        member.name.clone()
    } else {
        format!("{} ({})", member.name, browser.trim())
    };
    match shared.request_pairing(id, requester).await {
        Ok(code) => json_response(shared, StatusCode::OK, json!({ "code": code })),
        Err(reason) => error(shared, StatusCode::BAD_GATEWAY, &reason),
    }
}

/// Passes a member's request for `/h/<id>/<below>` to Mac `id` over a new circuit.
async fn proxy(
    shared: &Shared,
    mut request: Request<Incoming>,
    id: &str,
    below: &str,
) -> Response<Body> {
    let Some(member) = member(shared, request.headers()) else {
        return secure(shared, page::not_member());
    };
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return error(
            shared,
            StatusCode::METHOD_NOT_ALLOWED,
            "A Mac's page takes GET and HEAD only.",
        );
    }
    if !safe_path(below) {
        return error(shared, StatusCode::BAD_REQUEST, "That path is not allowed.");
    }
    let Some(host_cancel) = shared.host_cancel(id) else {
        return error(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "This Mac is not connected to the hub right now.",
        );
    };
    let upgrade = websocket_accept(request.headers()).is_some();
    if upgrade && !same_origin(shared, request.headers()) {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "A WebSocket must come from the hub's own pages.",
        );
    }
    let page_host = header_text(request.headers(), &header::HOST)
        .unwrap_or_default()
        .to_owned();

    let target = match request.uri().query() {
        Some(query) => format!("/{below}?{query}"),
        None => format!("/{below}"),
    };
    let mut forwarded = Request::builder().method(request.method()).uri(target);
    let headers = forwarded.headers_mut().expect("the builder is valid");
    for name in &FORWARDED_HEADERS {
        for value in request.headers().get_all(name) {
            headers.append(name.clone(), value.clone());
        }
    }
    // The Mac's page server accepts its loopback names, and a WebSocket whose Origin matches
    // Host; `localhost` without a port passes both checks without weakening them.
    headers.insert(header::HOST, HeaderValue::from_static("localhost"));
    if upgrade {
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    let Ok(forwarded) = forwarded.body(http_body_util::Empty::<Bytes>::new()) else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "That request is not valid.",
        );
    };
    let member_upgrade = upgrade.then(|| hyper::upgrade::on(&mut request));

    let socket = match shared.open_circuit(id).await {
        Ok(socket) => socket,
        Err(CircuitError::NotConnected) => {
            return error(
                shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "This Mac is not connected to the hub right now.",
            );
        }
        Err(CircuitError::Busy) => {
            return error(
                shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "This Mac has too many requests waiting; try again.",
            );
        }
        Err(_) => {
            return error(
                shared,
                StatusCode::GATEWAY_TIMEOUT,
                "The Mac did not answer in time.",
            );
        }
    };
    let io = TokioIo::new(WsByteStream::new(socket));
    let Ok((mut sender, connection)) = hyper::client::conn::http1::Builder::new()
        .handshake::<_, http_body_util::Empty<Bytes>>(io)
        .await
    else {
        return error(
            shared,
            StatusCode::BAD_GATEWAY,
            "The Mac's page did not answer.",
        );
    };
    let shutdown = shared.shutdown.clone();
    let session_cancel = member.cancel.clone();
    let mac_cancel = host_cancel.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = connection.with_upgrades() => {}
            () = session_cancel.cancelled() => {}
            () = mac_cancel.cancelled() => {}
            () = shutdown.cancelled() => {}
        }
    });
    let mut response =
        match tokio::time::timeout(RESPONSE_TIMEOUT, sender.send_request(forwarded)).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => {
                return error(
                    shared,
                    StatusCode::BAD_GATEWAY,
                    "The Mac's page did not answer.",
                );
            }
            Err(_) => {
                return error(
                    shared,
                    StatusCode::GATEWAY_TIMEOUT,
                    "The Mac's page did not answer in time.",
                );
            }
        };

    if let Some(member_upgrade) = member_upgrade
        && response.status() == StatusCode::SWITCHING_PROTOCOLS
    {
        let mac_upgrade = hyper::upgrade::on(&mut response);
        let session_cancel = member.cancel.clone();
        let shutdown = shared.shutdown.clone();
        tokio::spawn(async move {
            let (Ok(browser), Ok(mac)) = tokio::join!(member_upgrade, mac_upgrade) else {
                return;
            };
            let mut browser = TokioIo::new(browser);
            let mut mac = TokioIo::new(mac);
            tokio::select! {
                _ = tokio::io::copy_bidirectional_with_sizes(
                    &mut browser, &mut mac, MAX_CIRCUIT_CHUNK, MAX_CIRCUIT_CHUNK,
                ) => {}
                () = session_cancel.cancelled() => {}
                () = host_cancel.cancelled() => {}
                () = shutdown.cancelled() => {}
            }
        });
        let mut reply = Response::new(full(Bytes::new()));
        *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        let headers = reply.headers_mut();
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        for name in [
            header::SEC_WEBSOCKET_ACCEPT,
            header::SEC_WEBSOCKET_PROTOCOL,
            header::SEC_WEBSOCKET_EXTENSIONS,
        ] {
            if let Some(value) = response.headers().get(&name) {
                headers.insert(name, value.clone());
            }
        }
        return reply;
    }

    let (mut parts, body) = response.into_parts();
    let nominated: Vec<HeaderName> = parts
        .headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect();
    for name in DROPPED_RESPONSE_HEADERS.iter().chain(nominated.iter()) {
        parts.headers.remove(name);
    }
    parts.headers.remove("keep-alive");
    let policy = parts
        .headers
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|value| value.to_str().ok())
        .map(|policy| page_policy(policy, shared.policy.socket_source(&page_host)));
    if let Some(policy) = policy.and_then(|policy| HeaderValue::from_str(&policy).ok()) {
        parts
            .headers
            .insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    if shared.policy.secure_cookies() {
        parts.headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    Response::from_parts(parts, body.boxed_unsync())
}

/// A Mac page's `Content-Security-Policy` as served through the hub: in `connect-src`, the
/// WebSocket sources naming the Mac's own loopback names give way to the hub's.
pub fn page_policy(policy: &str, socket: Option<String>) -> String {
    policy
        .split(';')
        .map(|directive| {
            let directive = directive.trim();
            let mut parts = directive.split_whitespace();
            if !parts
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("connect-src"))
            {
                return directive.to_owned();
            }
            let mut sources: Vec<String> = parts
                .filter(|source| {
                    let lowered = source.to_ascii_lowercase();
                    let address = lowered
                        .strip_prefix("ws://")
                        .or_else(|| lowered.strip_prefix("wss://"));
                    !address.is_some_and(|address| {
                        crate::origin::authority(address)
                            .is_some_and(|(host, _)| crate::origin::is_loopback_name(&host))
                    })
                })
                .map(str::to_owned)
                .collect();
            if let Some(socket) = &socket
                && !sources.contains(socket)
            {
                sources.push(socket.clone());
            }
            format!("connect-src {}", sources.join(" "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_the_socket_source_only() {
        let policy = "default-src 'self'; connect-src 'self' ws://localhost wss://localhost wss://mac.example.com:*; frame-ancestors 'none'";
        assert_eq!(
            page_policy(policy, Some("wss://fleet.example.com".into())),
            "default-src 'self'; connect-src 'self' wss://mac.example.com:* wss://fleet.example.com; frame-ancestors 'none'"
        );
        assert_eq!(
            page_policy("connect-src 'self' ws://localhost", None),
            "connect-src 'self'"
        );
    }

    #[test]
    fn refuses_unsafe_paths() {
        for path in [
            "",
            "ws",
            "config.json",
            "assets/index-AbC.js",
            "downloads/abc_-",
        ] {
            assert!(safe_path(path), "{path}");
        }
        for path in [
            "../x",
            "assets/../x",
            "a//b",
            "%2e%2e/x",
            "a%2fb",
            "a\\b",
            "a%5cb",
            "%252e",
            "a b",
            "./x",
        ] {
            assert!(!safe_path(path), "{path}");
        }
    }
}
