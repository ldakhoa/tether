//! The hub's HTTP surface.
//!
//! | Route | Who | What |
//! | --- | --- | --- |
//! | `GET /healthz` | anyone | `ok` |
//! | `GET /`, `GET /join` | anyone | the fleet page (the join link is `/join#<secret>`) |
//! | `GET /fleet.js`, `GET /fleet.css` | anyone | the fleet page's script and style |
//! | `POST /api/join` | anyone with an invite | `{"secret"}` → a session cookie |
//! | `POST /api/leave` | a member | ends the session |
//! | `GET /api/fleet` | a member | the Macs, their load and their devices |
//! | `GET /api/resources?range=1h\|6h\|24h\|7d` | a member | each Mac's load over that time |
//! | `POST /api/hosts/<id>/pairing` | a member | `{"browser"}` → `{"code"}` from that Mac |
//! | `GET /h/<id>/`, its files | a member | the hub's copy of the browser page |
//! | `GET /h/<id>/config.json` | a member | Mac `<id>`'s settings for the page, as JSON |
//! | `GET /h/<id>/ws` | a member | the page's WebSocket to Mac `<id>` |
//! | `GET /h/<id>/downloads/<reference>` | a member | a file Mac `<id>` offered, as a download |
//! | `GET /hub/v1/control` | a Mac (bearer token) | the control channel |
//! | `GET /hub/v1/circuits/<id>` | a Mac (bearer token) | one circuit |
//!
//! Everything but `/healthz` and the two Mac endpoints (which browsers cannot authenticate to)
//! checks `Host`; WebSocket upgrades and every `POST` check `Origin` (see [`crate::origin`]).
//! Nothing else under `/h/<id>/` reaches a Mac. `status` does not come here: it asks over a Unix
//! socket in the state folder (see [`crate::status`]).

use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::json;
use tether_hub_link::WsByteStream;
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CONTROL_PATH, MAX_CIRCUIT_CHUNK, control_socket_config, websocket_config,
};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::fleet::{ACCOUNT_SESSIONS, CircuitError, JoinRefused, Member, SESSION_LIFETIME, Shared};
use crate::{ConnectionPermit, accounts, control, page};

mod devices;
mod library;
mod proxy;
mod refusals;
mod watch;

pub(crate) use watch::Watches;

pub type Body = UnsyncBoxBody<Bytes, std::io::Error>;

/// How long a Mac has to answer a request with its head, and to send all of `config.json`.
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest body the hub's own API reads.
const MAX_API_BODY: usize = 4 * 1024;

/// The policy of the hub's own pages and answers.
const HUB_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; media-src blob:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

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
    let mut response = json_response(shared, status, json!({ "error": sentence }));
    if status.is_server_error() {
        response
            .extensions_mut()
            .insert(Answered(sentence.to_owned()));
    }
    response
}

/// The sentence a server error told the client, for the hub's log when no [`Cause`] is known.
#[derive(Clone)]
struct Answered(String);

/// Why the hub could not answer, for its log only: it may name a path on the hub's machine, so
/// it never goes into an answer.
#[derive(Clone)]
struct Cause(String);

/// `response`, with `cause` for the hub's log line about it.
fn caused(mut response: Response<Body>, cause: impl std::fmt::Display) -> Response<Body> {
    response.extensions_mut().insert(Cause(cause.to_string()));
    response
}

/// The line the hub logs for an answer of HTTP 500 or 507, else None.
fn server_error_line(
    method: &Method,
    path: &str,
    peer: IpAddr,
    response: &Response<Body>,
) -> Option<String> {
    let status = response.status();
    if status != StatusCode::INTERNAL_SERVER_ERROR && status != StatusCode::INSUFFICIENT_STORAGE {
        return None;
    }
    let extensions = response.extensions();
    let cause = match (extensions.get::<Cause>(), extensions.get::<Answered>()) {
        (Some(Cause(cause)), _) => cause.clone(),
        (None, Some(Answered(sentence))) => format!("answered “{sentence}”"),
        (None, None) => "no cause was recorded".to_owned(),
    };
    Some(format!(
        "answered HTTP {} to {peer} for {method} {}: {cause}",
        status.as_u16(),
        crate::notices::shown(path.as_bytes())
    ))
}

/// Whether a person's browser is opening this address, which wants a page it can read; programs
/// that ask for `*/*` or `application/json` keep the JSON.
fn wants_page(method: &Method, headers: &HeaderMap) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && header_text(headers, &header::ACCEPT).is_some_and(|accept| {
            accept.split(',').any(|kind| {
                kind.split(';')
                    .next()
                    .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/html"))
            })
        })
}

/// Says that an address has nothing to open: a page for a browser, JSON for everything else.
fn missing(
    shared: &Shared,
    method: &Method,
    headers: &HeaderMap,
    what: page::Missing,
) -> Response<Body> {
    if wants_page(method, headers) {
        return secure(shared, page::missing(what));
    }
    let sentence = match what {
        page::Missing::Mac => "There is no Mac by that name in this fleet.",
        page::Missing::Page => "Nothing here.",
        page::Missing::Reserved => "This Mac is reserved for automation.",
    };
    error(shared, what.status(), sentence)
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

/// Answers one request, and logs an answer of HTTP 500 or 507 with its route and cause (at most
/// one such line a minute, see `crate::notices`).
pub async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    peer: IpAddr,
) -> Result<Response<Body>, Infallible> {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = route(shared.clone(), request, peer).await?;
    if let Some(line) = server_error_line(&method, &path, peer, &response) {
        shared
            .notices
            .log(crate::notices::Kind::ServerError, || line);
    }
    Ok(response)
}

async fn route(
    shared: Arc<Shared>,
    mut request: Request<Incoming>,
    peer: IpAddr,
) -> Result<Response<Body>, Infallible> {
    let path = request.uri().path().to_owned();
    if path == "/healthz" {
        let mut response = Response::new(full("ok\n"));
        response.headers_mut().insert(
            tether_hub_link::health::HUB_HEADER,
            HeaderValue::from_static("ok"),
        );
        return Ok(secure(&shared, response));
    }
    if path == CONTROL_PATH {
        return Ok(host_endpoint(shared, request, None, peer));
    }
    if let Some(circuit) = path.strip_prefix(CIRCUIT_PATH_PREFIX) {
        let circuit = circuit.to_owned();
        return Ok(host_endpoint(shared, request, Some(circuit), peer));
    }

    let peer = proxy::Peer::new(peer, &shared.trusted_proxies);
    if let Err(header) = peer.validate_host(&shared.policy, request.headers_mut()) {
        return Ok(refusals::host(
            &shared,
            request.headers(),
            &header,
            &peer,
            &path,
        ));
    }
    if request.method() == Method::POST
        && path.starts_with("/api/v1/sessions/")
        && path.ends_with("/reach")
    {
        return Ok(devices::handle(shared, request).await);
    }
    if request.method() == Method::GET {
        if path == "/api/v1/devices"
            || path.starts_with("/api/v1/devices/")
            || path.starts_with("/api/v1/sessions/")
        {
            return Ok(devices::handle(shared, request).await);
        }
        if let Some(id) = path.strip_prefix("/api/watch/") {
            return Ok(watch::view(shared, request, id));
        }
        if path == "/api/v1/watch" {
            return Ok(watch::publish(shared, request, None, "0"));
        }
        if let Some(route) = path.strip_prefix("/api/v1/runs/")
            && let Some((run, slot)) = route.split_once("/watch/")
        {
            return Ok(watch::publish(shared, request, Some(run), slot));
        }
    }
    if let Some(route) = path.strip_prefix("/api/v1/")
        && matches!(
            route.split('/').next(),
            Some("apps" | "builds" | "comments" | "recordings" | "runs" | "webhooks" | "settings")
        )
    {
        return Ok(library::handle(shared, request, route).await);
    }
    if request.method() == Method::POST && !same_origin(&shared, request.headers()) {
        return Ok(refusals::origin(
            &shared,
            request.headers(),
            peer.address(),
            &path,
            false,
        ));
    }

    let method = request.method().clone();
    let response = match (method.clone(), path.as_str()) {
        (
            Method::GET | Method::HEAD,
            "/" | "/join" | "/setup" | "/account" | "/accept" | "/reset",
        ) => {
            let account = !matches!(path.as_str(), "/" | "/join");
            secure(&shared, page::html(account, shared.page.as_ref()))
        }
        (
            Method::GET | Method::HEAD,
            "/dashboard/ui.js"
            | "/dashboard/theme.js"
            | "/dashboard/ui.css"
            | "/dashboard/selectorReview.js"
            | "/dashboard/THIRD-PARTY-LICENSES.txt",
        ) => match shared.page.as_ref().and_then(|page| page.file(&path[1..])) {
            Some(file) => secure(&shared, static_file(request.headers(), file)),
            None => missing(&shared, &method, request.headers(), page::Missing::Page),
        },
        (Method::GET | Method::HEAD, "/account.js") => secure(&shared, page::account_script()),
        (Method::GET | Method::HEAD, "/fleet.js") => secure(&shared, page::script()),
        (Method::GET | Method::HEAD, "/library.js") => secure(&shared, page::library_script()),
        (Method::GET | Method::HEAD, "/runs.js") => secure(&shared, page::runs_script()),
        (Method::GET | Method::HEAD, "/watch.js") => secure(&shared, page::watch_script()),
        (Method::GET | Method::HEAD, "/watch") => {
            let mut response = page::watch(shared.page.as_ref());
            if let Some(host) = header_text(request.headers(), &header::HOST)
                && let Some(socket) = shared.policy.socket_source(host)
                && let Ok(policy) = HeaderValue::from_str(&HUB_POLICY.replace(
                    "connect-src 'self'",
                    &format!("connect-src 'self' {socket}"),
                ))
            {
                response
                    .headers_mut()
                    .insert(header::CONTENT_SECURITY_POLICY, policy);
            }
            secure(&shared, response)
        }
        (Method::GET | Method::HEAD, "/fleet.css") => secure(&shared, page::style()),
        (Method::GET | Method::HEAD, "/fleet-icon.png") => secure(&shared, page::icon()),
        (Method::GET | Method::HEAD, "/favicon.ico") => {
            let mut response = Response::new(full(Bytes::new()));
            *response.status_mut() = StatusCode::NO_CONTENT;
            secure(&shared, response)
        }
        (Method::POST, "/api/join") => join(&shared, request).await,
        (Method::POST, "/api/leave") => leave(&shared, request.headers()),
        (Method::GET, "/api/account") => account(&shared, &request, &peer),
        (Method::POST, "/api/account") => change_account(&shared, request, &peer).await,
        (Method::GET, "/api/v1/fleet") => fleet_api(&shared, request.headers()),
        (Method::GET, "/api/fleet") => fleet(&shared, request.headers()).await,
        (Method::GET, "/api/resources") => resources(shared.clone(), &request).await,
        (Method::POST, path) if path.starts_with("/api/hosts/") => {
            let rest = path.strip_prefix("/api/hosts/").unwrap_or_default();
            if let Some(id) = rest.strip_suffix("/rescan") {
                rescan(&shared, request.headers(), id)
            } else if let Some(id) = rest.strip_suffix("/pairing") {
                let id = id.to_owned();
                pairing(&shared, request, &id).await
            } else if let Some(id) = rest.strip_suffix("/end-session") {
                let id = id.to_owned();
                change_session(&shared, request, &id, false).await
            } else if let Some(id) = rest.strip_suffix("/take-over") {
                let id = id.to_owned();
                change_session(&shared, request, &id, true).await
            } else {
                error(&shared, StatusCode::NOT_FOUND, "Nothing here.")
            }
        }
        (_, path) if path.starts_with("/h/") => {
            let rest = &path["/h/".len()..];
            match rest.split_once('/') {
                // `/h/` names no Mac; redirected, it would only become `/h//`.
                None if rest.is_empty() => {
                    missing(&shared, &method, request.headers(), page::Missing::Page)
                }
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
                    mac_address(&shared, request, &id, &below, &peer).await
                }
            }
        }
        (Method::GET | Method::HEAD, _) | (Method::POST, _) => {
            missing(&shared, &method, request.headers(), page::Missing::Page)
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
    peer: IpAddr,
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
        return refusals::upgrade(&shared, StatusCode::BAD_REQUEST, peer, request.uri().path());
    };
    // An upgraded connection counts towards the hub's limit for as long as it stays open.
    let permit = request.extensions().get::<ConnectionPermit>().cloned();
    match circuit {
        None => {
            let worker = shared.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if let Ok(upgraded) = hyper::upgrade::on(request).await {
                    let socket = WebSocketStream::from_raw_socket(
                        TokioIo::new(upgraded),
                        Role::Server,
                        Some(control_socket_config(Role::Server)),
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
                    let _ = deliver.send(crate::fleet::Circuit { socket, permit });
                }
            });
        }
    }
    switching(accept)
}

async fn read_json(request: Request<Incoming>) -> Option<serde_json::Value> {
    read_json_limit(request, MAX_API_BODY).await
}

async fn read_json_limit(request: Request<Incoming>, limit: usize) -> Option<serde_json::Value> {
    let body = Limited::new(request.into_body(), limit).collect();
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
    let previous = session_cookie(shared, request.headers());
    let secret = read_json(request)
        .await
        .and_then(|body| body.get("secret")?.as_str().map(str::to_owned));
    let joined = match secret {
        Some(secret) => shared.join(&secret, previous.as_deref()),
        None => Err(JoinRefused::Invalid),
    };
    let (cookie, name) = match joined {
        Ok(joined) => joined,
        Err(JoinRefused::Invalid) => {
            return error(
                shared,
                StatusCode::FORBIDDEN,
                "This invite link is not valid (any more). Ask whoever runs the hub for a new one.",
            );
        }
        Err(JoinRefused::Full) => {
            return error(
                shared,
                StatusCode::CONFLICT,
                "This invite link is already open in as many browsers as it may be. Ask whoever runs the hub for a new one.",
            );
        }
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
    if shared.fleet().has_accounts() {
        return error(
            shared,
            StatusCode::UNAUTHORIZED,
            "Sign in to see this fleet.",
        );
    }
    error(
        shared,
        StatusCode::UNAUTHORIZED,
        "Open the invite link you were given to join this fleet.",
    )
}

fn local_setup(shared: &Shared, request: &Request<Incoming>, peer: &proxy::Peer<'_>) -> bool {
    shared.policy.public().is_none()
        && peer.direct_loopback()
        && !request.headers().keys().any(|key| {
            matches!(key.as_str(), "forwarded" | "x-real-ip" | "via")
                || key.as_str().starts_with("x-forwarded-")
        })
}

fn account(shared: &Shared, request: &Request<Incoming>, peer: &proxy::Peer<'_>) -> Response<Body> {
    let member = member(shared, request.headers());
    let fleet = shared.fleet();
    let mut settings = member.and_then(|member| {
        let mut data = fleet.team.settings(&member.key).ok()?;
        data["other_sessions"] = json!(shared.other_sessions(&member.key));
        Some(data)
    });
    if let Some(data) = &mut settings
        && data["profile"]["role"] == "admin"
    {
        data["disconnect_grace"] = json!({
            "seconds": fleet.team.disconnect_grace(),
            "default": shared.session_grace.as_secs(),
        });
    }
    json_response(shared, StatusCode::OK, settings.unwrap_or_else(|| json!({
        "initialized": fleet.has_accounts(), "setup": !fleet.has_accounts() && local_setup(shared, request, peer),
    })))
}

fn account_error(shared: &Shared, failure: accounts::Error) -> Response<Body> {
    use accounts::Error;
    let status = match failure {
        Error::Invalid(_) => StatusCode::BAD_REQUEST,
        Error::Forbidden | Error::Refused(_) | Error::Expired => StatusCode::FORBIDDEN,
        Error::Credentials | Error::SignedOut => StatusCode::UNAUTHORIZED,
        Error::Initialized => StatusCode::CONFLICT,
        Error::Busy(_) => StatusCode::TOO_MANY_REQUESTS,
        Error::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let mut response = error(shared, status, &failure.to_string());
    if let Error::Store(cause) = &failure {
        response = caused(response, format!("the change was not saved: {cause}"));
    }
    if let Error::Busy(seconds) = failure {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
    }
    response
}

async fn change_account(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    let local = local_setup(shared, &request, peer);
    let client = peer.client(request.headers());
    if client == accounts::Client::Unknown {
        shared.sign_ins.warn_unknown_client(peer.address());
    }
    let previous = session_cookie(shared, request.headers());
    let Some(action) = read_json(request)
        .await
        .and_then(|body| serde_json::from_value::<accounts::Action>(body).ok())
    else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Check the fields and try again.",
        );
    };
    let turn = if action.needs_member() {
        // Refused here, so that requests without a session never wait in the members' queue.
        let Some(member) = previous.as_deref().and_then(|cookie| shared.member(cookie)) else {
            return account_error(shared, accounts::Error::SignedOut);
        };
        shared.sign_ins.member_turn(&member.key).await
    } else {
        shared.sign_ins.stranger_turn(client).await
    };
    let Some(turn) = turn else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    let cookie = previous.clone();
    let worker = shared.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        accounts::apply(&worker, action, cookie.as_deref(), local, client)
    })
    .await;
    match result {
        Ok(Ok(accounts::Reply::SignedIn(key))) => {
            if let Some(cookie) = previous {
                shared.leave(&cookie);
            }
            let cookie = shared.open_session(key, accounts::LIFETIME, ACCOUNT_SESSIONS);
            let mut response = json_response(shared, StatusCode::OK, json!({}));
            response.headers_mut().insert(
                header::SET_COOKIE,
                session_set_cookie(shared, &cookie, accounts::LIFETIME.as_secs()),
            );
            response
        }
        Ok(Ok(accounts::Reply::Changed(mut value))) => {
            if let (Some(origin), Some(link)) = (shared.policy.public(), value["link"].as_str()) {
                value["link"] = json!(format!("{}{link}", origin.serialized()));
            }
            json_response(shared, StatusCode::OK, value)
        }
        Ok(Err(failure)) => account_error(shared, failure),
        Err(failure) => caused(
            error(
                shared,
                StatusCode::INTERNAL_SERVER_ERROR,
                "The hub could not make this change.",
            ),
            format!("the account change stopped: {failure}"),
        ),
    }
}

fn fleet_api(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    shared.refresh();
    let fleet = shared.fleet();
    if bearer(headers)
        .and_then(|token| fleet.team.api_key(token, false))
        .is_none()
    {
        return error(
            shared,
            StatusCode::UNAUTHORIZED,
            "A fleet API token with view access is required.",
        );
    }
    json_response(
        shared,
        StatusCode::OK,
        json!({"hosts":shared.listing(), "now":crate::fleet::now()}),
    )
}

async fn fleet(shared: &Arc<Shared>, headers: &HeaderMap) -> Response<Body> {
    let Some(member) = member(shared, headers) else {
        return not_member(shared);
    };
    let fleet = shared.fleet();
    let reader = shared.clone();
    let builds = fleet.team.actor(&member.key).is_some();
    let Ok(mut hosts) = tokio::task::spawn_blocking(move || reader.device_listing(builds)).await
    else {
        return error(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "The fleet is busy. Try again.",
        );
    };
    let role = fleet.team.dashboard(&member.key, &mut hosts);
    if role == Some(crate::accounts::Role::Admin) {
        shared.attach_runtimes(&mut hosts);
    }
    json_response(
        shared,
        StatusCode::OK,
        json!({
            "member": member.name,
            "workspace": fleet.team.workspace(),
            "accounts": fleet.has_accounts(),
            "role": role,
            // The id Macs know this member by, so the page tells the member's own devices.
            "member_id": member.id,
            "device_views": fleet.team.device_views(&member.key),
            "max_build_bytes": library::build_limit(),
            "session_grace_seconds": fleet.team.disconnect_grace().unwrap_or(shared.session_grace.as_secs()),
            "default_grace_seconds": shared.session_grace.as_secs(),
            "hosts": hosts,
            // Without the browser page the fleet page says so instead of offering to open Macs.
            "page": shared.page.is_some(),
            // The hub's clock, for how long ago a Mac was last seen.
            "now": crate::fleet::now(),
        }),
    )
}

/// The ranges of the Resources view: how far back, and how long each point is.
pub const RANGES: [(&str, i64, i64); 4] = [
    ("1h", 3600, 60),
    ("6h", 6 * 3600, 5 * 60),
    ("24h", 24 * 3600, 10 * 60),
    ("7d", 7 * 24 * 3600, 3600),
];

async fn resources(shared: Arc<Shared>, request: &Request<Incoming>) -> Response<Body> {
    if member(&shared, request.headers()).is_none() {
        return not_member(&shared);
    }
    let asked = request
        .uri()
        .query()
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix("range="))
        .unwrap_or("24h");
    let Some(&(range, span, step)) = RANGES.iter().find(|(name, ..)| *name == asked) else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Ask for a range of 1h, 6h, 24h or 7d.",
        );
    };
    let now = crate::fleet::now();
    // Points start at multiples of `step`; the last one holds the time now.
    let to = (now.div_euclid(step) + 1) * step;
    let from = to - span;
    let reader = shared.clone();
    let read = tokio::task::spawn_blocking(move || {
        let samples = reader.history.range(from, to, step)?;
        let recent = reader
            .history
            .hosts_since(now - crate::history::KEEP.as_secs() as i64)?;
        Ok::<_, rusqlite::Error>((samples, recent))
    })
    .await;
    let unreadable = |cause: String| {
        caused(
            error(
                &shared,
                StatusCode::INTERNAL_SERVER_ERROR,
                "The hub could not read its load history.",
            ),
            cause,
        )
    };
    let (mut samples, recent) = match read {
        Ok(Ok(read)) => read,
        Ok(Err(failure)) => {
            return unreadable(format!(
                "could not read the load history in {}: {failure}",
                shared.history.path().display()
            ));
        }
        Err(failure) => return unreadable(format!("reading the load history stopped: {failure}")),
    };
    let hosts: Vec<serde_json::Value> = shared
        .listing()
        .into_iter()
        .filter_map(|host| {
            let id = host["id"].as_str()?.to_owned();
            let connected = host["connected"].as_bool() == Some(true);
            if !connected && !recent.contains(&id) {
                return None;
            }
            let points: Vec<serde_json::Value> = samples
                .remove(&id)
                .unwrap_or_default()
                .into_iter()
                .map(|bucket| {
                    json!({
                        "t": bucket.start,
                        "cpu": crate::fleet::round1(bucket.cpu),
                        "cpu_max": crate::fleet::round1(bucket.cpu_max),
                        "memory": crate::fleet::round1(bucket.memory),
                        "memory_max": crate::fleet::round1(bucket.memory_max),
                        "memory_total_bytes": bucket.memory_total_bytes,
                        "starting": bucket.starting,
                        "free": bucket.free,
                        "devices": bucket.devices,
                    })
                })
                .collect();
            Some(json!({
                "id": id,
                "name": host["name"],
                "connected": connected,
                "samples": points,
            }))
        })
        .collect();
    json_response(
        &shared,
        StatusCode::OK,
        json!({
            "range": range,
            "from": from,
            "to": to,
            "step": step,
            "now": now,
            "hosts": hosts,
        }),
    )
}

fn rescan(shared: &Shared, headers: &HeaderMap, id: &str) -> Response<Body> {
    use crate::fleet::Rescan;
    let Some(member) = member(shared, headers) else {
        return not_member(shared);
    };
    if shared
        .fleet()
        .team
        .actor(&member.key)
        .is_none_or(|actor| actor.role != crate::accounts::Role::Admin)
    {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Only administrators can rescan a Mac.",
        );
    }
    match shared.rescan(id) {
        Rescan::Requested => json_response(shared, StatusCode::ACCEPTED, json!({"ok": true})),
        Rescan::Unavailable => error(
            shared,
            StatusCode::CONFLICT,
            "Connect a Mac that supports rescanning.",
        ),
        Rescan::Limited => error(
            shared,
            StatusCode::TOO_MANY_REQUESTS,
            "A rescan was requested recently. Try again shortly.",
        ),
        Rescan::Busy => error(shared, StatusCode::SERVICE_UNAVAILABLE, "The Mac is busy."),
    }
}

async fn pairing(shared: &Shared, request: Request<Incoming>, id: &str) -> Response<Body> {
    let Some(member) = member(shared, request.headers()) else {
        return not_member(shared);
    };
    if shared.browser_disabled(id) {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "This Mac is reserved for automation.",
        );
    }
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
    match shared.request_pairing(id, requester, &member).await {
        Ok(code) => json_response(shared, StatusCode::OK, json!({ "code": code })),
        Err(_) if member.cancel.is_cancelled() => not_member(shared),
        Err(reason) => error(shared, StatusCode::BAD_GATEWAY, &reason),
    }
}

/// End or transfer the member hold identified by the current device and session report.
/// Only a legacy Mac may accept a device-only end from the reported owner. The Mac
/// checks ownership and the supplied session ID again before acting.
async fn change_session(
    shared: &Shared,
    request: Request<Incoming>,
    id: &str,
    transfer: bool,
) -> Response<Body> {
    let cookie = session_cookie(shared, request.headers());
    let body = read_json(request).await.unwrap_or_default();
    let Some(member) = cookie.as_deref().and_then(|cookie| shared.member(cookie)) else {
        return not_member(shared);
    };
    let Some(device) = body
        .get("device")
        .and_then(|value| value.as_str())
        .filter(|device| !device.is_empty() && device.len() <= 200)
    else {
        return error(shared, StatusCode::BAD_REQUEST, "Choose a device.");
    };
    let session = match body.get("session") {
        None => None,
        Some(value) => match value.as_str() {
            Some(value) if !value.is_empty() && value.len() <= 200 => Some(value),
            _ => return error(shared, StatusCode::BAD_REQUEST, "Choose a valid session."),
        },
    };
    let admin = shared
        .fleet()
        .team
        .actor(&member.key)
        .is_some_and(|actor| actor.role == crate::accounts::Role::Admin);
    if transfer && !admin {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Only administrators can take over a connected session.",
        );
    }
    if transfer && session.is_none() {
        return error(shared, StatusCode::BAD_REQUEST, "Choose a valid session.");
    }
    let replacement = transfer.then(|| uuid::Uuid::new_v4().to_string().to_ascii_uppercase());
    match shared
        .change_session(id, &member, device, session, admin, replacement.as_deref())
        .await
    {
        Ok(()) if transfer => {
            json_response(shared, StatusCode::OK, json!({ "session": replacement }))
        }
        Ok(()) => json_response(shared, StatusCode::OK, json!({ "ended": true })),
        Err(_) if member.cancel.is_cancelled() => not_member(shared),
        Err(reason) => error(shared, StatusCode::CONFLICT, &reason),
    }
}

// MARK: A Mac's address, `/h/<id>/`
//
// What a browser receives here comes from the hub, never from the Mac as it was sent: the page
// and its files are the hub's own copy, `config.json` is the hub's re-serialisation of the JSON
// object the Mac sent, and a download is always an attachment under a sandbox. The Mac's own
// response heads are never passed on, apart from a few headers a download needs, and a Mac is
// asked for nothing but those three kinds of request.

/// The page's `Content-Security-Policy` under `/h/<id>/`, with `socket`, the hub's WebSocket
/// source for the request's host, in `connect-src`.
///
/// The Mac serves the same page under its own policy, `BrowserHosts.contentSecurityPolicy` in
/// `Packages/TetherRemote/Sources/TetherRemoteHost/BrowserHosts.swift`: the two must allow the
/// same page, so change them together.
pub fn page_policy(socket: Option<String>) -> String {
    let mut connect = vec!["'self'".to_owned()];
    connect.extend(socket);
    [
        "default-src 'self'".to_owned(),
        "script-src 'self' 'wasm-unsafe-eval'".to_owned(),
        format!("connect-src {}", connect.join(" ")),
        "img-src 'self' blob: data:".to_owned(),
        "media-src 'self' blob:".to_owned(),
        "style-src 'self'".to_owned(),
        "object-src 'none'".to_owned(),
        "base-uri 'none'".to_owned(),
        "form-action 'none'".to_owned(),
        "frame-ancestors 'none'".to_owned(),
    ]
    .join("; ")
}

/// The policy of a download, so that it can never act as a document of the hub's origin.
const DOWNLOAD_POLICY: &str = "sandbox; default-src 'none'";
/// The largest `config.json` the hub takes from a Mac.
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
/// The kinds of file Tether offers for download; anything else is sent as plain bytes.
const DOWNLOAD_TYPES: [&str; 5] = [
    "video/mp4",
    "video/quicktime",
    "image/png",
    "image/jpeg",
    "application/zip",
];
/// The headers of a Mac's download answer that reach the member: length, ranges, validators.
const DOWNLOAD_HEADERS: [HeaderName; 5] = [
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::ETAG,
    header::LAST_MODIFIED,
];
/// A download reference: 32 random bytes in unpadded base64url, as the Mac makes them
/// (`BrowserDownloads.referenceLength`).
const DOWNLOAD_REFERENCE_LENGTH: usize = 43;
/// How the page's files are kept: those with a hash in their names for long, but only by the
/// member's browser, since everything under `/h/` is for members only.
const IMMUTABLE_CACHE: &str = "private, max-age=31536000, immutable";
const REVALIDATED_CACHE: &str = "no-cache";

/// A member's request for `/h/<id>/<below>`.
async fn mac_address(
    shared: &Shared,
    request: Request<Incoming>,
    id: &str,
    below: &str,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    let Some(member) = member(shared, request.headers()) else {
        return secure(shared, page::not_member(shared.fleet().has_accounts()));
    };
    if !shared.knows_host(id) {
        return missing(
            shared,
            request.method(),
            request.headers(),
            page::Missing::Mac,
        );
    }
    if shared.browser_disabled(id) {
        return missing(
            shared,
            request.method(),
            request.headers(),
            page::Missing::Reserved,
        );
    }
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        let mut response = error(
            shared,
            StatusCode::METHOD_NOT_ALLOWED,
            "A Mac's address takes GET and HEAD only.",
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }
    if below == "ws" {
        return socket(shared, request, id, &member, peer.address()).await;
    }
    if below == "config.json" {
        let video_link = peer.video_link(request.headers(), shared.policy.secure_cookies());
        return config(shared, id, &member, video_link).await;
    }
    if let Some(reference) = below.strip_prefix("downloads/") {
        return download(shared, &method, id, reference, &member).await;
    }
    page_file(shared, &method, request.headers(), below)
}

/// A file of the hub's copy of the page, or a 404 that never reaches the Mac.
fn page_file(shared: &Shared, method: &Method, headers: &HeaderMap, below: &str) -> Response<Body> {
    let Some(page) = &shared.page else {
        if below.is_empty() || below == "index.html" {
            return secure(shared, page::without_page());
        }
        return missing(shared, method, headers, page::Missing::Page);
    };
    let Some(file) = page.file(below) else {
        return missing(shared, method, headers, page::Missing::Page);
    };
    let mut response = static_file(headers, file);
    let host = header_text(headers, &header::HOST).unwrap_or_default();
    if let Ok(policy) = HeaderValue::from_str(&page_policy(shared.policy.socket_source(host))) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    secure(shared, response)
}

fn static_file(headers: &HeaderMap, file: &crate::webpage::PageFile) -> Response<Body> {
    let accepted: Vec<&str> = headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    let variant = file.choose(&accepted);
    let unchanged = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == variant.etag);
    let mut response = if unchanged {
        let mut response = Response::new(full(Bytes::new()));
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        let mut response = Response::new(full(variant.body.clone()));
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(file.content_type),
        );
        if let Some(encoding) = variant.encoding {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        }
        response
    };
    let answer = response.headers_mut();
    if let Ok(etag) = HeaderValue::from_str(&variant.etag) {
        answer.insert(header::ETAG, etag);
    }
    answer.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if file.immutable {
            IMMUTABLE_CACHE
        } else {
            REVALIDATED_CACHE
        }),
    );
    if file.varies() {
        answer.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    response
}

/// Sends one request to Mac `id`'s page server over a new circuit and waits for the head of the
/// answer; on failure, the answer to give the member instead.
async fn ask_mac(
    shared: &Shared,
    id: &str,
    member: &Member,
    request: Request<Empty<Bytes>>,
) -> Result<Response<Incoming>, Response<Body>> {
    let not_connected = || {
        error(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "This Mac is not connected to the hub right now.",
        )
    };
    let Some(host_cancel) = shared.host_cancel(id) else {
        return Err(not_connected());
    };
    let circuit = match shared.open_circuit(id).await {
        Err(CircuitError::AutomationOnly) => {
            return Err(error(
                shared,
                StatusCode::FORBIDDEN,
                "This Mac is reserved for automation.",
            ));
        }
        Ok(circuit) => circuit,
        Err(CircuitError::Busy) => {
            return Err(error(
                shared,
                StatusCode::SERVICE_UNAVAILABLE,
                "This Mac has too many requests waiting; try again.",
            ));
        }
        Err(CircuitError::TimedOut) => {
            return Err(error(
                shared,
                StatusCode::GATEWAY_TIMEOUT,
                "The Mac did not answer in time.",
            ));
        }
        Err(_) => return Err(not_connected()),
    };
    let no_answer = || {
        error(
            shared,
            StatusCode::BAD_GATEWAY,
            "The Mac's page did not answer.",
        )
    };
    let io = TokioIo::new(WsByteStream::new(circuit.socket));
    let Ok((mut sender, connection)) = hyper::client::conn::http1::Builder::new()
        .handshake::<_, Empty<Bytes>>(io)
        .await
    else {
        return Err(no_answer());
    };
    let permit = circuit.permit;
    let shutdown = shared.shutdown.clone();
    let session_cancel = member.cancel.clone();
    tokio::spawn(async move {
        // The circuit counts as a connection for as long as it carries anything.
        let _permit = permit;
        tokio::select! {
            _ = connection.with_upgrades() => {}
            () = session_cancel.cancelled() => {}
            () = host_cancel.cancelled() => {}
            () = shutdown.cancelled() => {}
        }
    });
    match tokio::time::timeout(RESPONSE_TIMEOUT, sender.send_request(request)).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(_)) => Err(no_answer()),
        Err(_) => Err(error(
            shared,
            StatusCode::GATEWAY_TIMEOUT,
            "The Mac's page did not answer in time.",
        )),
    }
}

/// A request to the Mac's page server for `path`, with the only `Host` it needs: `localhost`
/// without a port passes its check of loopback names without weakening it.
fn to_mac(path: &str) -> http::request::Builder {
    Request::get(path).header(header::HOST, "localhost")
}

/// `GET /h/<id>/ws`: the page's WebSocket, spliced to the Mac's once both sides upgraded. The
/// remote-control session inside is encrypted between the browser and the Mac.
async fn socket(
    shared: &Shared,
    mut request: Request<Incoming>,
    id: &str,
    member: &Member,
    peer: IpAddr,
) -> Response<Body> {
    let Some(accept) = websocket_accept(request.headers()) else {
        return refusals::upgrade(
            shared,
            StatusCode::UPGRADE_REQUIRED,
            peer,
            request.uri().path(),
        );
    };
    if !same_origin(shared, request.headers()) {
        return refusals::origin(shared, request.headers(), peer, request.uri().path(), true);
    }
    // The Mac takes a WebSocket only from its own loopback origin.
    let mut forwarded = to_mac("/ws")
        .header(header::ORIGIN, "http://localhost")
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket");
    let headers = forwarded.headers_mut().expect("the builder is valid");
    for name in [
        header::SEC_WEBSOCKET_KEY,
        header::SEC_WEBSOCKET_VERSION,
        header::SEC_WEBSOCKET_PROTOCOL,
        header::SEC_WEBSOCKET_EXTENSIONS,
    ] {
        for value in request.headers().get_all(&name) {
            headers.append(name.clone(), value.clone());
        }
    }
    let Ok(forwarded) = forwarded.body(Empty::new()) else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "That request is not valid.",
        );
    };
    let permit = request.extensions().get::<ConnectionPermit>().cloned();
    let member_upgrade = hyper::upgrade::on(&mut request);
    let mut response = match ask_mac(shared, id, member, forwarded).await {
        Ok(response) => response,
        Err(answer) => return answer,
    };
    if response.status() != StatusCode::SWITCHING_PROTOCOLS {
        return error(
            shared,
            StatusCode::BAD_GATEWAY,
            &format!(
                "This Mac's page did not take the connection (HTTP {}).",
                response.status().as_u16()
            ),
        );
    }
    let mac_upgrade = hyper::upgrade::on(&mut response);
    let session_cancel = member.cancel.clone();
    let host_cancel = shared.host_cancel(id).unwrap_or_default();
    let shutdown = shared.shutdown.clone();
    tokio::spawn(async move {
        // The member's socket counts as a connection for as long as it is open.
        let _permit = permit;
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
    let mut reply = switching(accept);
    // What the browser offered and the Mac chose; the browser refuses anything it did not offer.
    for name in [
        header::SEC_WEBSOCKET_PROTOCOL,
        header::SEC_WEBSOCKET_EXTENSIONS,
    ] {
        if let Some(value) = header_text(response.headers(), &name)
            .and_then(|value| HeaderValue::from_str(value).ok())
        {
            reply.headers_mut().insert(name, value);
        }
    }
    reply
}

/// `GET /h/<id>/config.json`: the Mac's settings for the page, which the hub reads as a JSON
/// object and writes out again itself, with `"fleetHub": true` added.
async fn config(shared: &Shared, id: &str, member: &Member, video_link: &str) -> Response<Body> {
    let Ok(request) = to_mac("/config.json")
        .header(header::ACCEPT, "application/json")
        .body(Empty::new())
    else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "That request is not valid.",
        );
    };
    let response = match ask_mac(shared, id, member, request).await {
        Ok(response) => response,
        Err(answer) => return answer,
    };
    let refused = |sentence: &str| error(shared, StatusCode::BAD_GATEWAY, sentence);
    if response.status() != StatusCode::OK {
        return refused(&format!(
            "This Mac's page answered with HTTP {} instead of its settings.",
            response.status().as_u16()
        ));
    }
    if response.headers().contains_key(header::CONTENT_ENCODING) {
        return refused("This Mac sent its settings encoded, which the hub does not read.");
    }
    let body = Limited::new(response.into_body(), MAX_CONFIG_BYTES).collect();
    let body = match tokio::time::timeout(RESPONSE_TIMEOUT, body).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(failure)) if failure.is::<LengthLimitError>() => {
            return refused("This Mac's settings are larger than the hub takes (64 KiB).");
        }
        Ok(Err(_)) => return refused("The Mac's page did not answer."),
        Err(_) => {
            return error(
                shared,
                StatusCode::GATEWAY_TIMEOUT,
                "The Mac's page did not answer in time.",
            );
        }
    };
    match serde_json::from_slice::<serde_json::Value>(&body) {
        Ok(serde_json::Value::Object(mut settings)) => {
            // Tells the page that it is the hub's copy, so that when it and Tether on the Mac
            // share no protocol version it can say which of the two to update.
            settings.insert("fleetHub".into(), serde_json::Value::Bool(true));
            settings.insert("fleetVideoLink".into(), json!(video_link));
            // Only the hub can advertise account-backed actions. A Mac's own
            // settings must not turn on services this hub does not provide.
            settings.remove("fleetQA");
            settings.remove("fleetCapture");
            settings.remove("fleetMember");
            if shared.fleet().has_accounts() {
                settings.insert(
                    "fleetMember".into(),
                    serde_json::Value::String(member.id.clone()),
                );
            }
            json_response(shared, StatusCode::OK, serde_json::Value::Object(settings))
        }
        Ok(_) => refused("This Mac's settings are not a JSON object."),
        Err(_) => refused("This Mac's settings are not JSON."),
    }
}

/// `GET /h/<id>/downloads/<reference>`: a file the Mac offered the page, always as a download.
async fn download(
    shared: &Shared,
    method: &Method,
    id: &str,
    reference: &str,
    member: &Member,
) -> Response<Body> {
    let well_formed = reference.len() == DOWNLOAD_REFERENCE_LENGTH
        && reference
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !well_formed {
        return error(shared, StatusCode::NOT_FOUND, "No such download.");
    }
    if method != Method::GET {
        // A HEAD would use up the reference, which is good for one download.
        let mut response = error(
            shared,
            StatusCode::METHOD_NOT_ALLOWED,
            "A download is taken once, with GET.",
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET"));
        return response;
    }
    let Ok(request) = to_mac(&format!("/downloads/{reference}")).body(Empty::new()) else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "That request is not valid.",
        );
    };
    let response = match ask_mac(shared, id, member, request).await {
        Ok(response) => response,
        Err(answer) => return answer,
    };
    match response.status() {
        StatusCode::OK | StatusCode::PARTIAL_CONTENT => {}
        StatusCode::NOT_FOUND | StatusCode::GONE => {
            return error(
                shared,
                StatusCode::NOT_FOUND,
                "This download is no longer there: each is taken once, within 15 minutes, while the page that asked for it stays open.",
            );
        }
        status => {
            return error(
                shared,
                StatusCode::BAD_GATEWAY,
                &format!(
                    "This Mac's page answered the download with HTTP {}.",
                    status.as_u16()
                ),
            );
        }
    }
    if response.headers().contains_key(header::CONTENT_ENCODING) {
        return error(
            shared,
            StatusCode::BAD_GATEWAY,
            "This Mac sent the download encoded, which the hub does not pass on.",
        );
    }
    let (parts, body) = response.into_parts();
    let mut reply = Response::new(body.map_err(std::io::Error::other).boxed_unsync());
    *reply.status_mut() = parts.status;
    let headers = reply.headers_mut();
    for name in &DOWNLOAD_HEADERS {
        if let Some(value) =
            header_text(&parts.headers, name).and_then(|value| HeaderValue::from_str(value).ok())
        {
            headers.insert(name.clone(), value);
        }
    }
    let kind = header_text(&parts.headers, &header::CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .map(|essence| essence.trim().to_ascii_lowercase())
        .and_then(|essence| DOWNLOAD_TYPES.iter().find(|known| **known == essence))
        .copied()
        .unwrap_or("application/octet-stream");
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    let name = header_text(&parts.headers, &header::CONTENT_DISPOSITION).and_then(download_name);
    headers.insert(header::CONTENT_DISPOSITION, attachment(name.as_deref()));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(DOWNLOAD_POLICY),
    );
    secure(shared, reply)
}

/// The file name a `Content-Disposition` value gives, made safe to save under: its last path
/// segment, without control, formatting or reserved characters and leading dots, at most 120
/// characters; None when nothing is left.
pub fn download_name(disposition: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for (key, value) in header_parameters(disposition) {
        if key == "filename*" {
            // RFC 8187: charset'language'percent-encoded bytes; only UTF-8 is read.
            let mut pieces = value.splitn(3, '\'');
            let charset = pieces.next().unwrap_or_default();
            let encoded = pieces.nth(1);
            if charset.eq_ignore_ascii_case("utf-8")
                && let Some(bytes) = encoded.and_then(percent_decode)
            {
                extended = String::from_utf8(bytes).ok();
            }
        } else if key == "filename" {
            plain = Some(value);
        }
    }
    let name = extended.or(plain)?;
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut cleaned = String::new();
    for character in last.chars() {
        let unsafe_character = character.is_control()
            || ":*?\"<>|".contains(character)
            // Bidirectional and invisible formatting marks, which can disguise an extension.
            || matches!(character, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}');
        let character = if unsafe_character { ' ' } else { character };
        if character.is_whitespace() && cleaned.ends_with(' ') {
            continue;
        }
        cleaned.push(if character.is_whitespace() {
            ' '
        } else {
            character
        });
    }
    let cleaned: String = cleaned
        .trim()
        .trim_start_matches('.')
        .trim()
        .chars()
        .take(120)
        .collect();
    let cleaned = cleaned.trim_end().to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// The parameters after the first item of a header value such as `attachment; filename="a;b"`:
/// each key in lower case with its value, a quoted value unquoted (RFC 9110's quoted-string, where
/// a backslash escapes the next character), so a `;` inside quotes belongs to the value.
fn header_parameters(value: &str) -> Vec<(String, String)> {
    let mut parameters = Vec::new();
    let Some((_, mut rest)) = value.split_once(';') else {
        return parameters;
    };
    loop {
        rest = rest.trim_start_matches([' ', '\t', ';']);
        if rest.is_empty() {
            return parameters;
        }
        let key_end = rest.find(['=', ';']).unwrap_or(rest.len());
        let key = rest[..key_end].trim().to_ascii_lowercase();
        let Some(after) = rest[key_end..].strip_prefix('=') else {
            // A key without a value: skipped.
            rest = &rest[key_end..];
            continue;
        };
        let after = after.trim_start();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut text = String::new();
            let mut end = quoted.len();
            let mut characters = quoted.char_indices();
            while let Some((index, character)) = characters.next() {
                match character {
                    '\\' => text.extend(characters.next().map(|(_, escaped)| escaped)),
                    '"' => {
                        end = index + 1;
                        break;
                    }
                    other => text.push(other),
                }
            }
            parameters.push((key, text));
            // Whatever follows the closing quote, up to the next `;`, is not part of the value.
            let after_quote = &quoted[end..];
            rest = &after_quote[after_quote.find(';').unwrap_or(after_quote.len())..];
        } else {
            let end = after.find(';').unwrap_or(after.len());
            parameters.push((key, after[..end].trim().to_owned()));
            rest = &after[end..];
        }
    }
}

fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(decoded)
}

/// `Content-Disposition: attachment`, with `name` as an ASCII fallback and as UTF-8
/// (RFC 6266, RFC 8187) when there is one.
pub fn attachment(name: Option<&str>) -> HeaderValue {
    let Some(name) = name else {
        return HeaderValue::from_static("attachment");
    };
    let fallback: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_graphic() && character != '"' && character != '\\'
                || character == ' '
            {
                character
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    HeaderValue::from_str(&format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}"
    ))
    .unwrap_or(HeaderValue::from_static("attachment"))
}

#[cfg(test)]
mod account_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_hubs_socket_in_the_page_policy() {
        let policy = page_policy(Some("wss://fleet.example.com".into()));
        assert!(policy.contains("connect-src 'self' wss://fleet.example.com;"));
        assert!(policy.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(policy.contains("frame-ancestors 'none'"));
        assert!(page_policy(None).contains("connect-src 'self';"));
    }

    #[test]
    fn makes_download_names_safe() {
        let cases = [
            (
                "attachment; filename=\"Test iPhone.mp4\"; filename*=UTF-8''Test%20iPhone%20%E2%9C%93.mp4",
                Some("Test iPhone ✓.mp4"),
            ),
            ("attachment; filename=\"plain.mov\"", Some("plain.mov")),
            ("inline; filename=../../etc/passwd", Some("passwd")),
            ("attachment; filename=\"..\\\\..\\\\x.mp4\"", Some("x.mp4")),
            ("attachment; filename=\".hidden\"", Some("hidden")),
            (
                "attachment; filename*=UTF-8''evil%E2%80%AEpm4.exe",
                Some("evil pm4.exe"),
            ),
            ("attachment; filename=\"a\r\nb.mp4\"", Some("a b.mp4")),
            ("attachment; filename=\"...\"", None),
            ("attachment", None),
            ("attachment; filename*=ISO-8859-1''x.mp4", None),
            // A `;` inside quotes is part of the name, and cannot start a parameter.
            (
                "attachment; filename=\"Test; final.mp4\"",
                Some("Test; final.mp4"),
            ),
            (
                "attachment; filename=\"x.mp4; filename*=UTF-8''evil.exe\"",
                Some("x.mp4; filename =UTF-8''evil.exe"),
            ),
            (
                "attachment;filename=\"a\\\"b\\\\c.mp4\" ; size=3",
                Some("c.mp4"),
            ),
            ("attachment; filename=plain.mp4;size=3", Some("plain.mp4")),
            (
                "attachment; filename=\"unclosed; name.mp4",
                Some("unclosed; name.mp4"),
            ),
            ("attachment; nothing; filename=a.mp4", Some("a.mp4")),
        ];
        for (disposition, expected) in cases {
            assert_eq!(
                download_name(disposition).as_deref(),
                expected,
                "{disposition}"
            );
        }
        let long = format!("attachment; filename=\"{}.mp4\"", "a".repeat(400));
        assert_eq!(download_name(&long).unwrap().chars().count(), 120);
    }

    #[test]
    fn writes_an_attachment_with_both_names() {
        assert_eq!(
            attachment(Some("Test iPhone ✓.mp4")),
            "attachment; filename=\"Test iPhone _.mp4\"; filename*=UTF-8''Test%20iPhone%20%E2%9C%93.mp4"
        );
        assert_eq!(attachment(None), "attachment");
    }

    #[test]
    fn logs_server_errors_with_their_route_and_cause() {
        let peer: IpAddr = "192.0.2.4".parse().unwrap();
        let answer = |status| {
            let mut response = Response::new(full(""));
            *response.status_mut() = status;
            response
        };
        for status in [
            StatusCode::OK,
            StatusCode::BAD_REQUEST,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert_eq!(
                server_error_line(&Method::GET, "/", peer, &answer(status)),
                None
            );
        }
        let mut failed = answer(StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            server_error_line(&Method::POST, "/api/account", peer, &failed).unwrap(),
            "answered HTTP 500 to 192.0.2.4 for POST /api/account: no cause was recorded"
        );
        failed.extensions_mut().insert(Answered(
            "The hub could not save the account change.".into(),
        ));
        assert_eq!(
            server_error_line(&Method::POST, "/api/account", peer, &failed).unwrap(),
            "answered HTTP 500 to 192.0.2.4 for POST /api/account: answered “The hub could not save the account change.”"
        );
        let failed = caused(
            failed,
            "could not save hub.json in /Users/someone/hub: Disk full",
        );
        assert_eq!(
            server_error_line(&Method::POST, "/api/account", peer, &failed).unwrap(),
            "answered HTTP 500 to 192.0.2.4 for POST /api/account: could not save hub.json in /Users/someone/hub: Disk full"
        );
        let full = answer(StatusCode::INSUFFICIENT_STORAGE);
        let line = server_error_line(&Method::POST, "/api/v1/builds\r\nforged", peer, &full);
        assert_eq!(
            line.unwrap(),
            "answered HTTP 507 to 192.0.2.4 for POST /api/v1/builds%0D%0Aforged: no cause was recorded"
        );
    }
}
