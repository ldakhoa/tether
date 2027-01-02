//! The hub's HTTP surface.
//!
//! | Route | Who | What |
//! | --- | --- | --- |
//! | `GET /healthz` | anyone | `ok` |
//! | `GET /`, `GET /join` | anyone | the fleet page (the join link is `/join#<secret>`) |
//! | `GET /fleet.js`, `GET /fleet.css` | anyone | the fleet page's script and style |
//! | `POST /api/join` | anyone with an invite | `{"secret"}` → a session cookie |
//! | `POST /api/v1/hosts/join` | a Mac with its link | `{"secret"}` → its host token, once |
//! | `POST /api/account/check-link` | anyone | preview a personal invitation or check a password reset |
//! | `POST /api/leave` | a member | ends the session |
//! | `POST /api/account/sign-in-proxy` | through the sign-in proxy | sign in again, link or unlink |
//! | `POST /api/account/logo` | an administrator | replace the workspace logo with a PNG or JPEG |
//! | `GET /api/account/logo/<version>` | a member | the current workspace logo |
//! | `PUT`, `DELETE /api/v1/profile/picture` | a signed-in person | set or remove their own picture |
//! | `GET /api/v1/people/pictures`, `/<id>/picture/<version>` | a member | who has a picture, and one of them |
//! | `/api/v1/admin/…` | an administrator, or their token | holds, settings, tokens and Macs (see `admin`) |
//! | `GET /api/fleet` | a member | the Macs, their load and their devices |
//! | `POST /api/v1/builders` | device and write tokens of one member | request and return a simulator build |
//! | `GET /api/account/bookings`, `GET …/booking-stats`, `GET` or `POST …/bookings/<id>`, `…/cancel`, `/renew`, `/handover`, `/handover/revoke`, `/close-run` | a member | what their own device tokens hold and wait for |
//! | `GET /api/account/devices/explain`, `/catalog`, `/baselines` | a developer | what their own device tokens may use |
//! | `GET /api/account/delivery` | an administrator | mail availability and approved review destinations |
//! | `GET /api/account/overview` | a member | the fleet in numbers, and the member's waiting bookings |
//! | `GET /api/operations/attention` | an administrator | what needs someone now, worst first |
//! | `POST /api/operations/bookings/<id>/handover`, `/revoke` | an administrator | a secret with which somebody finishes that booking, or its end |
//! | `POST /api/hosts/<id>/drain`, `/resume` | an administrator | pause agents on a Mac, or let them in again |
//! | `POST /api/hosts/<id>/remove` | an administrator | `{"confirm": "<its name>"}` takes a Mac out of the fleet |
//! | `GET /api/resources?range=1h\|6h\|24h\|7d` | a member | each Mac's load over that time |
//! | `GET /api/components`, `/api/components/<id>` | an administrator | iOS runtimes and Android images: what Macs allow and run, and one request |
//! | `POST /api/components` | an administrator | asks chosen Macs to list, install or remove one |
//! | `GET /api/hosts/<id>/devices/<device>/preview` | a member | a small still of a device no person holds |
//! | `POST /api/hosts/<id>/pairing` | a member | `{"browser"}` → `{"code"}` from that Mac |
//! | `POST /api/hosts/<id>/capture` | the signed-in holder | confirm opt-in and current draft scope without sending any actions |
//! | `POST /api/hosts/<id>/qa` | signed-in member | review a specific target and confirm each approved QA step once |
//! | `GET /h/<id>/`, its files | a member | the hub's copy of the browser page |
//! | `GET /booked/`, its files | a member | the same page for a dashboard booking |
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

use std::collections::HashSet;
use std::convert::Infallible;
use std::io::Write;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::json;
use tether_hub_link::WsByteStream;
use tether_hub_link::cli_login;
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CONTROL_PATH, MAX_CIRCUIT_CHUNK, control_socket_config, websocket_config,
};
use tether_hub_link::refusal::Code;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::fleet::{ACCOUNT_SESSIONS, CircuitError, JoinRefused, Member, SESSION_LIFETIME, Shared};
use crate::webpage::accepts_gzip;
use crate::{ConnectionPermit, accounts, control, page};

mod admin;
mod browser;
mod builders;
mod cli_logins;
mod components;
mod devices;
mod hosts;
mod library;
pub(crate) mod listening;
mod logo;
mod mac_join;
mod operations;
mod overview;
mod picture;
mod proxy;
mod refusals;
mod sessions;
mod sign_in_proxy;
mod watch;

pub(crate) use devices::{BookingEnded, Bookings, saves_ended, watch_release};
pub(crate) use devices::{DirectHolds, LeaseKeys};
pub(crate) use watch::Watches;

pub type Body = UnsyncBoxBody<Bytes, std::io::Error>;

/// How long a Mac's page has to answer a request passed on to it with its head, and to send all
/// of `config.json`: the `host-reply-wait` setting.
fn host_reply_wait(shared: &Shared) -> Duration {
    Duration::from_secs(shared.limits().host_reply_wait)
}

/// Default limit for small JSON requests such as account changes.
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

fn json_response(
    shared: &Shared,
    status: StatusCode,
    mut value: serde_json::Value,
) -> Response<Body> {
    describe(status, &mut value);
    let mut response = Response::new(full(value.to_string()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    secure(shared, response)
}

/// The longest body [`polled_response`] sends as it is.
const GZIP_OVER: usize = 1024;

/// A 200 answer the fleet page asks for again and again, gzipped when the request takes it and
/// that makes it smaller. Not for an answer that holds a secret beside text an outsider can
/// choose: the length of a compressed answer tells something of what is in it.
fn polled_response(shared: &Shared, gzip: bool, value: serde_json::Value) -> Response<Body> {
    let plain = value.to_string();
    let packed = (gzip && plain.len() > GZIP_OVER)
        .then(|| {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(plain.as_bytes()).ok()?;
            encoder.finish().ok()
        })
        .flatten()
        .filter(|packed| packed.len() < plain.len());
    let compressed = packed.is_some();
    let mut response = Response::new(match packed {
        Some(packed) => full(packed),
        None => full(plain),
    });
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if compressed {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    secure(shared, response)
}

/// Gives a JSON error the fields a script reads beside the sentence: `code`, the status's own
/// one unless the caller named a more exact one, and `retryable`.
pub(crate) fn describe(status: StatusCode, value: &mut serde_json::Value) {
    if !(status.is_client_error() || status.is_server_error()) {
        return;
    }
    let Some(fields) = value
        .as_object_mut()
        .filter(|fields| fields.contains_key("error"))
    else {
        return;
    };
    let code = fields
        .get("code")
        .and_then(|word| Code::parse(word.as_str()?))
        .unwrap_or(Code::for_status(status.as_u16()));
    fields.insert("code".into(), code.word().into());
    fields.insert("retryable".into(), code.retryable().into());
    if code.outcome_unknown() {
        fields.insert("outcome".into(), "unknown".into());
    }
}

/// A refusal with no more exact reason than its status.
fn error(shared: &Shared, status: StatusCode, sentence: &str) -> Response<Body> {
    refuse(
        shared,
        status,
        Code::for_status(status.as_u16()),
        sentence,
        None,
    )
}

/// A refusal for the reason `code`. With `after`, the answer says in how many seconds the
/// request is worth sending again, in `Retry-After` and in the body.
fn refuse(
    shared: &Shared,
    status: StatusCode,
    code: Code,
    sentence: &str,
    after: Option<u64>,
) -> Response<Body> {
    let mut value = json!({ "error": sentence, "code": code.word() });
    if let Some(seconds) = after {
        value["retryAfterSeconds"] = json!(seconds);
    }
    let mut response = json_response(shared, status, value);
    if let Some(seconds) = after {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, seconds.into());
    }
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
    sender: impl std::fmt::Display,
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
        "answered HTTP {} to {sender} for {method} {}: {cause}",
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
    error(shared, what.status(), what.sentence())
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
#[cfg(test)]
pub async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    peer: IpAddr,
    direct_tls: bool,
) -> Result<Response<Body>, Infallible> {
    let via = if direct_tls {
        Via::Tls(peer)
    } else {
        Via::Plain(peer)
    };
    handle_via(shared, request, via).await
}

/// How a connection reached the hub.
#[derive(Clone)]
pub(crate) enum Via {
    /// The HTTP listener: a client, or a proxy named in `--trusted-proxies`.
    Plain(IpAddr),
    /// The hub's own HTTPS listener (`--https`).
    Tls(IpAddr),
    /// The hub's SSH tunnel (`--tunnel`): the HTTPS proxy on the tunnel's server, which counts as
    /// a trusted proxy and is never a local client.
    Tunnel,
}

impl Via {
    /// Who the hub talks to on this connection, with the proxies in `trusted`.
    fn peer<'a>(&self, trusted: &'a HashSet<IpAddr>) -> proxy::Peer<'a> {
        match self {
            Self::Tls(address) => proxy::Peer::direct(*address),
            Self::Plain(address) => proxy::Peer::new(*address, trusted),
            Self::Tunnel => proxy::Peer::tunnel(trusted),
        }
    }
}

/// [`handle`] for a connection that came in as `via`.
pub(crate) async fn handle_via(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    via: Via,
) -> Result<Response<Body>, Infallible> {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let sender = via.peer(&shared.trusted_proxies).sender(request.headers());
    let mut admitted = None;
    let response = route(shared.clone(), request, via, &mut admitted).await?;
    let response = sign_in_proxy::finish(&shared, admitted, response);
    if let Some(line) = server_error_line(&method, &path, sender, &response) {
        shared
            .notices
            .log(crate::notices::Kind::ServerError, || line);
    }
    Ok(response)
}

async fn route(
    shared: Arc<Shared>,
    mut request: Request<Incoming>,
    via: Via,
    admitted: &mut Option<sign_in_proxy::Admission>,
) -> Result<Response<Body>, Infallible> {
    if matches!(via, Via::Tls(_)) {
        // The TLS socket has one public authority. Loopback aliases belong
        // to the local HTTP socket and proxy headers have no role here.
        let mut hosts = request.headers().get_all(header::HOST).iter();
        let host = hosts
            .next()
            .and_then(|v| v.to_str().ok())
            .and_then(crate::origin::authority);
        let matches = host.is_some_and(|(name, port)| {
            shared
                .policy
                .public()
                .is_some_and(|origin| name == origin.host && port.unwrap_or(443) == origin.port)
        });
        if !matches || hosts.next().is_some() {
            return Ok(error(
                &shared,
                StatusCode::MISDIRECTED_REQUEST,
                "Use the configured HTTPS origin.",
            ));
        }
        if request
            .headers()
            .get_all(header::ORIGIN)
            .iter()
            .any(|origin| {
                origin
                    .to_str()
                    .ok()
                    .and_then(crate::origin::Origin::parse)
                    .as_ref()
                    != shared.policy.public()
            })
        {
            return Ok(error(
                &shared,
                StatusCode::FORBIDDEN,
                "Use the configured HTTPS origin.",
            ));
        }
    }
    let path = request.uri().path().to_owned();
    if path == "/healthz" {
        // The tunnel's probe: through the tunnel it proves the public address, on another
        // listener it shows that this machine reaches the hub directly.
        if let Some(sightings) = shared.tunnel_sightings.get() {
            sightings.saw(request.uri().query(), matches!(via, Via::Tunnel));
        }
        let mut response = Response::new(full("ok\n"));
        response.headers_mut().insert(
            tether_hub_link::health::HUB_HEADER,
            HeaderValue::from_static("ok"),
        );
        return Ok(secure(&shared, response));
    }
    let sender = via.peer(&shared.trusted_proxies).sender(request.headers());
    if let Some(token) = bearer(request.headers()) {
        shared.note_token(token);
    }
    if path == CONTROL_PATH {
        return Ok(host_endpoint(shared, request, None, sender));
    }
    if let Some(circuit) = path.strip_prefix(CIRCUIT_PATH_PREFIX) {
        let circuit = circuit.to_owned();
        return Ok(host_endpoint(shared, request, Some(circuit), sender));
    }

    let peer = via.peer(&shared.trusted_proxies);
    if let Err(header) = peer.validate_host(&shared.policy, request.headers_mut()) {
        return Ok(refusals::host(
            &shared,
            request.headers(),
            &header,
            &peer,
            &path,
        ));
    }
    if path.starts_with("/api/v1/")
        && let Some(refusal) = refusals::client(&shared, request.headers())
    {
        return Ok(refusal);
    }
    *admitted = sign_in_proxy::admit(&shared, &mut request, &peer).await;
    if path == tether_hub_link::builder::PATH && request.method() == Method::POST {
        return Ok(builders::handle(shared, request).await);
    }
    if matches!(*request.method(), Method::GET | Method::POST)
        && path.starts_with("/api/v1/bookings/")
    {
        return Ok(devices::handle(shared, request).await);
    }
    if request.method() == Method::POST
        && path.starts_with("/api/v1/sessions/")
        && path.ends_with("/reach")
    {
        return Ok(devices::handle(shared, request).await);
    }
    if request.method() == Method::GET {
        if path == "/api/v1/devices"
            || path == "/api/v1/baselines"
            || path == "/api/v1/catalog"
            || path == "/api/v1/launch-defaults"
            || path.starts_with("/api/v1/devices/")
            || path.starts_with("/api/v1/sessions/")
            || matches!(path.as_str(), "/api/v1/token" | "/api/v1/status")
            || path == tether_hub_link::lease::CHANNEL_PATH
        {
            return Ok(devices::handle(shared, request).await);
        }
        if let Some(rest) = path.strip_prefix("/api/watch/device/") {
            let (host, device) = rest.split_once('/').unwrap_or((rest, ""));
            return Ok(watch::standing(shared, request, host, device));
        }
        if let Some(id) = path.strip_prefix("/api/watch/") {
            return Ok(watch::view(shared, request, id, false));
        }
        if let Some(id) = path.strip_prefix("/api/grid/") {
            return Ok(watch::view(shared, request, id, true));
        }
        if path == "/api/account/live" {
            return Ok(watch::directory(&shared, request.headers()));
        }
        if path == "/api/account/overview" {
            return Ok(overview::get(&shared, request.headers()));
        }
        if path == "/api/account/sessions" {
            return Ok(sessions::list(shared, &request).await);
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
    let protected = protected(&shared.policy, request.headers(), &via, &peer);
    if path.starts_with("/api/operations/") {
        return Ok(operations::handle(shared, request, protected).await);
    }
    // These take methods and callers of their own, and check the origin themselves.
    if let Some(rest) = path.strip_prefix("/api/v1/admin/") {
        return Ok(admin::handle(shared.clone(), request, rest, protected, sender).await);
    }
    if path == "/api/v1/profile/picture"
        && matches!(*request.method(), Method::PUT | Method::DELETE)
    {
        let client = peer.client(request.headers());
        return Ok(picture::change(&shared, request, client, sender).await);
    }
    if path.starts_with("/api/v1/people/") && request.method() == Method::GET {
        return Ok(picture::read(&shared, &request));
    }
    if request.method() == Method::POST
        && matches!(path.as_str(), cli_login::START | cli_login::TOKEN)
    {
        return Ok(cli_logins::command_line(&shared, request, &peer).await);
    }
    if request.method() == Method::POST && path == tether_hub_link::mac_join::PATH {
        return Ok(mac_join::join(&shared, request, &peer).await);
    }
    if request.method() == Method::POST
        && !same_origin(&shared, request.headers())
        && !script_change(&shared, &path, request.headers())
    {
        return Ok(refusals::origin(
            &shared,
            request.headers(),
            sender,
            &path,
            false,
        ));
    }

    let method = request.method().clone();
    let response = match (method.clone(), path.as_str()) {
        (
            Method::GET | Method::HEAD,
            "/"
            | "/join"
            | "/setup"
            | "/account"
            | "/accept"
            | "/reset"
            | "/confirm-email"
            | cli_login::PAGE,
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
        (Method::GET | Method::HEAD, "/account.js") => secure(
            &shared,
            static_file(request.headers(), &page::ACCOUNT_SCRIPT),
        ),
        (Method::GET | Method::HEAD, "/fleet.js") => {
            secure(&shared, static_file(request.headers(), &page::SCRIPT))
        }
        (Method::GET | Method::HEAD, "/library.js") => secure(
            &shared,
            static_file(request.headers(), &page::LIBRARY_SCRIPT),
        ),
        (Method::GET | Method::HEAD, "/runs.js") => {
            secure(&shared, static_file(request.headers(), &page::RUNS_SCRIPT))
        }
        (Method::GET | Method::HEAD, "/watch.js") => {
            secure(&shared, static_file(request.headers(), &page::WATCH_SCRIPT))
        }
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
        (Method::GET | Method::HEAD, "/fleet.css") => {
            secure(&shared, static_file(request.headers(), &page::STYLE))
        }
        (Method::GET | Method::HEAD, "/fleet-icon.png") => {
            secure(&shared, static_file(request.headers(), &page::ICON))
        }
        (Method::GET | Method::HEAD, "/favicon.ico") => {
            let mut response = Response::new(full(Bytes::new()));
            *response.status_mut() = StatusCode::NO_CONTENT;
            secure(&shared, response)
        }
        (Method::POST, "/api/join") => join(&shared, request).await,
        (Method::POST, "/api/account/check-link") => {
            let client = peer.client(request.headers());
            check_link(&shared, client, request).await
        }
        (Method::GET, "/api/v1/invitations/verify") => {
            let client = peer.client(request.headers());
            let token = request
                .uri()
                .query()
                .unwrap_or_default()
                .split('&')
                .find_map(|pair| pair.strip_prefix("token="))
                .unwrap_or_default()
                .to_owned();
            invitation(&shared, client, &token).await
        }
        (Method::POST, "/api/leave") => leave(&shared, request.headers()),
        (Method::GET, "/api/account/delivery") => delivery(&shared, request.headers()),
        (Method::GET, "/api/account/readiness") => {
            devices::dashboard_readiness(&shared, &request).await
        }
        (
            Method::GET,
            "/api/account/devices/explain" | "/api/account/catalog" | "/api/account/baselines",
        ) => devices::own_devices(&shared, &request).await,
        (Method::GET, path)
            if path.starts_with("/api/account/bookings/") && path.ends_with("/screen") =>
        {
            devices::page_screen(&shared, request)
        }
        (Method::GET, path)
            if path == "/api/account/booking-stats"
                || path.starts_with("/api/account/bookings/") =>
        {
            devices::own_report(&shared, &request)
        }
        (Method::GET, "/api/account/bookings") => devices::own_bookings(&shared, request.headers()),
        (Method::POST, path) if path.starts_with("/api/account/bookings/") => {
            devices::own_booking(&shared, request).await
        }
        (Method::GET, path) if path.starts_with("/api/account/logo/") => {
            logo::read(&shared, &request)
        }
        (Method::POST, "/api/account/logo") => {
            let client = peer.client(request.headers());
            logo::upload(&shared, request, client).await
        }
        (Method::GET, "/api/account/cli-logins") => cli_logins::offered(&shared, request.headers()),
        (Method::POST, "/api/account/cli-logins") => {
            cli_logins::decide(&shared, request, &peer).await
        }
        (Method::GET, "/api/account") => account(&shared, &request, &peer),
        (Method::POST, "/api/account") => change_account(&shared, request, &peer).await,
        (Method::POST, sign_in_proxy::PATH) => sign_in_proxy::change(&shared, request, &peer).await,
        (Method::GET, "/api/v1/fleet") => fleet_api(&shared, request.headers()),
        (Method::GET, "/api/fleet") => fleet(&shared, request.headers()).await,
        (Method::GET | Method::POST, path)
            if path == "/api/components" || path.starts_with("/api/components/") =>
        {
            components::handle(&shared, request).await
        }
        (Method::GET, "/api/resources") => resources(shared.clone(), &request).await,
        (Method::GET, path) if path.starts_with("/api/hosts/") && path.ends_with("/preview") => {
            preview(&shared, &request).await
        }
        (Method::POST, path) if path.starts_with("/api/hosts/") => {
            let rest = path.strip_prefix("/api/hosts/").unwrap_or_default();
            if let Some(id) = rest.strip_suffix("/rescan") {
                rescan(&shared, request.headers(), id)
            } else if let Some(id) = rest.strip_suffix("/drain") {
                let id = id.to_owned();
                hosts::change(&shared, request, &id, hosts::Change::Drain).await
            } else if let Some(id) = rest.strip_suffix("/resume") {
                let id = id.to_owned();
                hosts::change(&shared, request, &id, hosts::Change::Resume).await
            } else if let Some(id) = rest.strip_suffix("/remove") {
                let id = id.to_owned();
                hosts::change(&shared, request, &id, hosts::Change::Remove).await
            } else if let Some(id) = rest.strip_suffix("/pairing") {
                let id = id.to_owned();
                pairing(&shared, request, &id).await
            } else if let Some(id) = rest.strip_suffix("/capture") {
                browser::capture(&shared, request, id).await
            } else if let Some(id) = rest.strip_suffix("/qa") {
                browser::qa(&shared, request, id).await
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
        (method @ (Method::GET | Method::HEAD), path) if path.starts_with("/booked/") => {
            // Only the hub's copy of the device page. No Mac, pairing, downloads or tool socket.
            if member(&shared, request.headers()).is_none() {
                secure(&shared, page::not_member(shared.fleet().has_accounts()))
            } else {
                page_file(
                    &shared,
                    &method,
                    request.headers(),
                    &path["/booked/".len()..],
                )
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

/// A script's account change: it names no origin and signs itself with an API token, which a page
/// of another site cannot do without this hub's permission. `change_account` then takes nothing
/// but the token from it.
fn script_change(shared: &Shared, path: &str, headers: &HeaderMap) -> bool {
    path == "/api/account"
        && !headers.contains_key(header::ORIGIN)
        && bearer(headers).is_some_and(|token| {
            shared.refresh();
            shared.fleet().team.api_key(token, false).is_some()
        })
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
    sender: proxy::Sender,
) -> Response<Body> {
    let Some(record) = bearer(request.headers()).and_then(|token| shared.authenticate_host(token))
    else {
        // Anyone can knock: the event names no token and no address, and repeats collapse. A
        // known Mac whose token expired is named, so that its alert reaches someone.
        let detail = match bearer(request.headers()) {
            Some(token) => match shared.expired_host(token) {
                Some(record) => crate::journal::Detail::mac(&record.id, Some(&record.name))
                    .reason("token-expired"),
                None => crate::journal::Detail::default().reason("unknown-token"),
            },
            None => crate::journal::Detail::default().reason("no-token"),
        };
        shared
            .notices
            .events
            .record_detail(crate::journal::Event::Refused, None, detail);
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "The hub does not know this Mac's token. Ask whoever runs the hub for a new one.",
        );
    };
    let Some(accept) = websocket_accept(request.headers()) else {
        return refusals::upgrade(
            &shared,
            StatusCode::BAD_REQUEST,
            sender,
            request.uri().path(),
        );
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

/// The refusal of a request that says its body is not JSON, on a route that reads JSON. One
/// that names no content type, or has no body, is taken as JSON.
fn not_json(shared: &Shared, request: &Request<Incoming>) -> Option<Response<Body>> {
    other_type(request).then(|| error(shared, StatusCode::UNSUPPORTED_MEDIA_TYPE, NOT_JSON))
}

const NOT_JSON: &str = "Send the body as JSON, with the content type application/json.";

fn other_type(request: &Request<Incoming>) -> bool {
    !hyper::body::Body::is_end_stream(request.body())
        && request.headers().contains_key(header::CONTENT_TYPE)
        && !header_text(request.headers(), &header::CONTENT_TYPE).is_some_and(json_type)
}

fn json_type(value: &str) -> bool {
    let essence = value.split(';').next().unwrap_or_default().trim();
    essence.eq_ignore_ascii_case("application/json")
}

async fn read_json(request: Request<Incoming>) -> Option<serde_json::Value> {
    read_json_limit(request, MAX_API_BODY).await
}

async fn read_json_limit(request: Request<Incoming>, limit: usize) -> Option<serde_json::Value> {
    read_typed_json(request, limit).await
}

async fn read_typed_json<T: serde::de::DeserializeOwned>(
    request: Request<Incoming>,
    limit: usize,
) -> Option<T> {
    let body = Limited::new(request.into_body(), limit).collect();
    let body = tokio::time::timeout(Duration::from_secs(10), body)
        .await
        .ok()?
        .ok()?
        .to_bytes();
    serde_json::from_slice(if body.is_empty() { b"{}" } else { &body }).ok()
}

async fn join(shared: &Shared, request: Request<Incoming>) -> Response<Body> {
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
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

/// The browser keeps the fragment out of the request URL. No account change,
/// password check or cookie is needed to preview a personal link.
async fn check_link(
    shared: &Shared,
    client: accounts::Client,
    request: Request<Incoming>,
) -> Response<Body> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Check {
        secret: String,
        reset: bool,
    }
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    let Some(Check { secret, reset }) = read_typed_json(request, 1024).await else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Check the link and its purpose.",
        );
    };
    let Some(_turn) = shared.sign_ins.stranger_turn(client).await else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    let details = if reset {
        shared
            .valid_reset(&secret)
            .then(|| json!({"valid":true,"role":null,"workspace":null}))
    } else {
        shared.invitation(&secret).and_then(|(role, workspace)| {
            role.map(|role| json!({"valid":true,"role":role,"workspace":workspace}))
        })
    };
    match details {
        Some(info) => json_response(shared, StatusCode::OK, info),
        None => account_error(shared, accounts::Error::Expired),
    }
}

/// Says what an invitation is for before anyone uses it. One that never existed, was used,
/// withdrawn or has expired gets the same answer, and the secret is written nowhere. It waits its
/// turn as joining does.
async fn invitation(shared: &Shared, client: accounts::Client, secret: &str) -> Response<Body> {
    let Some(_turn) = shared.sign_ins.stranger_turn(client).await else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    match shared.invitation(secret) {
        Some((role, workspace)) => json_response(
            shared,
            StatusCode::OK,
            json!({ "valid": true, "role": role, "workspace": workspace }),
        ),
        None => error(
            shared,
            StatusCode::NOT_FOUND,
            "This invite link is not valid (any more).",
        ),
    }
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
    shared.policy.public().is_none() && peer.direct_loopback() && !passed_on(request.headers())
}

/// What a proxy says the client's own request came over.
const FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");

/// Whether a proxy says it passed the request on.
fn passed_on(headers: &HeaderMap) -> bool {
    headers.keys().any(|key| {
        matches!(key.as_str(), "forwarded" | "x-real-ip" | "via")
            || key.as_str().starts_with("x-forwarded-")
    })
}

/// Whether nobody between the client and the hub could read the request, or the refusal of an
/// administrator token on it. It could not be read if it came over HTTPS, to the hub itself or to
/// a proxy in front of it that says so, or if it never left this computer.
///
/// A proxy has to say so: one that also takes plain HTTP and sends no word of it looks the same
/// as one that does not. On loopback a proxy nobody named in `--trusted-proxies` is told by the
/// public name in `Host`, because a program on this computer uses a loopback name.
fn protected(
    policy: &crate::origin::OriginPolicy,
    headers: &HeaderMap,
    via: &Via,
    peer: &proxy::Peer<'_>,
) -> Result<(), &'static str> {
    if matches!(via, Via::Tls(_)) {
        return Ok(());
    }
    let loopback_name = || {
        header_text(headers, &header::HOST)
            .and_then(crate::origin::authority)
            .is_some_and(|(name, _)| crate::origin::is_loopback_name(&name))
    };
    if peer.direct_loopback()
        && !passed_on(headers)
        && (policy.public().is_none() || loopback_name())
    {
        return Ok(());
    }
    let proxied =
        peer.only_host(policy).is_some() || (peer.direct_loopback() && policy.public().is_some());
    // None as well when the header came more than once.
    match header_text(headers, &FORWARDED_PROTO) {
        Some(scheme) if proxied && scheme.eq_ignore_ascii_case("https") => Ok(()),
        Some(scheme) if scheme.eq_ignore_ascii_case("http") => Err(admin::UNPROTECTED),
        _ if proxied => Err(admin::UNSAID),
        _ => Err(admin::UNPROTECTED),
    }
}

/// Show only what is in force, never the mail configuration or signing secrets.
fn delivery(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    let Some(user) = member(shared, headers) else {
        return not_member(shared);
    };
    if !shared
        .fleet()
        .team
        .actor(&user.key)
        .is_some_and(|actor| actor.role == accounts::Role::Admin)
    {
        return account_error(shared, accounts::Error::Forbidden);
    }
    match crate::webhooks::approved(&shared.history.database()) {
        Ok(urls) => json_response(
            shared,
            StatusCode::OK,
            json!({
                "email_delivery": shared.mailer.is_some(), "approved": urls
            }),
        ),
        Err(_) => error(
            shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The hub could not read the approved review destinations.",
        ),
    }
}

fn account(shared: &Shared, request: &Request<Incoming>, peer: &proxy::Peer<'_>) -> Response<Body> {
    let member = member(shared, request.headers());
    // Read before the accounts are, as the administrator's token list does.
    let (connected, seen) = match &member {
        Some(_) => (shared.connected_hosts(), shared.history.last_seen()),
        None => Default::default(),
    };
    let fleet = shared.fleet();
    let mut settings = member.and_then(|member| {
        let mut data = fleet.team.settings(&member.key).ok()?;
        data["other_sessions"] = json!(shared.other_sessions(&member.key));
        Some(data)
    });
    if let Some(tokens) = settings
        .as_mut()
        .and_then(|data| data["tokens"].as_array_mut())
    {
        for token in tokens {
            let used = shared.token_last_used(
                token["id"].as_str().unwrap_or_default(),
                token["host"].as_str(),
                &connected,
                &seen,
            );
            token["last_used"] = json!(used);
        }
    }
    if let Some(data) = &mut settings
        && data["profile"]["role"] == "admin"
    {
        if shared.mailer.is_some() {
            data["email_delivery"] = json!(true);
        }
        data["disconnect_grace"] = json!({
            "seconds": fleet.team.disconnect_grace(),
            "default": shared.session_grace.as_secs(),
        });
    }
    let mut value = settings.unwrap_or_else(|| json!({
        "initialized": fleet.has_accounts(), "setup": !fleet.has_accounts() && local_setup(shared, request, peer),
    }));
    sign_in_proxy::account_fields(shared, request, &mut value);
    json_response(shared, StatusCode::OK, value)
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
    let after = match failure {
        Error::Busy(seconds) => Some(u64::from(seconds)),
        _ => None,
    };
    let mut response = refuse(
        shared,
        status,
        Code::for_status(status.as_u16()),
        &failure.to_string(),
        after,
    );
    if let Error::Store(cause) = &failure {
        response = caused(response, format!("the change was not saved: {cause}"));
    }
    response
}

async fn change_account(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    let local = local_setup(shared, &request, peer);
    let client = peer.client(request.headers());
    if client == accounts::Client::Unknown {
        shared.sign_ins.warn_unknown_client(peer.address());
    } else if peer.unlisted() && passed_on(request.headers()) {
        shared.sign_ins.warn_unlisted_proxy(peer.address());
    }
    // Without an origin only the token counts: see `script_change`.
    let scripted = !same_origin(shared, request.headers());
    let previous = session_cookie(shared, request.headers()).filter(|_| !scripted);
    let headers = request.headers().clone();
    let identity = sign_in_proxy::identity(&request);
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
    // A script's API token reaches only its owner's favorites and saved device views. Anything
    // else asked for without an origin, signing in included, is refused like any other such
    // request.
    if scripted && !action.personal() {
        return refusals::origin(
            shared,
            &headers,
            peer.sender(&headers),
            "/api/account",
            false,
        );
    }
    let mut token = None;
    let turn = if action.needs_member() {
        // Refused here, so that requests without a session never wait in the members' queue.
        let member = previous.as_deref().and_then(|cookie| shared.member(cookie));
        let key = match member {
            Some(member) => member.key,
            None => {
                let value = bearer(&headers).filter(|_| action.personal());
                shared.refresh();
                let fleet = shared.fleet();
                let Some((key, _)) = value.and_then(|value| fleet.team.api_key(value, false))
                else {
                    return account_error(shared, accounts::Error::SignedOut);
                };
                token = value.map(str::to_owned);
                key.to_owned()
            }
        };
        shared.sign_ins.member_turn(&key).await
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
        match token {
            Some(token) => accounts::apply_with_token(&worker, action, &token),
            None => accounts::apply_with_sign_in(
                &worker,
                action,
                cookie.as_deref(),
                local,
                client,
                identity.as_ref(),
            ),
        }
    })
    .await;
    match result {
        Ok(Ok(accounts::Reply::SignedIn(key, answer))) => {
            if let Some(cookie) = previous {
                shared.leave(&cookie);
            }
            let cookie = shared.open_session(key, accounts::LIFETIME, ACCOUNT_SESSIONS);
            let mut response = json_response(shared, StatusCode::OK, answer);
            response.headers_mut().insert(
                header::SET_COOKIE,
                session_set_cookie(shared, &cookie, accounts::LIFETIME.as_secs()),
            );
            response
        }
        Ok(Ok(accounts::Reply::Deliver(delivery))) => {
            match accounts::deliver(shared, previous.as_deref(), &delivery).await {
                Ok(value) => json_response(shared, StatusCode::OK, value),
                Err(failure) => account_error(shared, failure),
            }
        }
        Ok(Ok(accounts::Reply::Letters(value, letters))) => {
            let sender = shared.clone();
            // After the answer: how long a relay takes must not say which mail was sent.
            tokio::spawn(async move {
                let Some(mailer) = &sender.mailer else {
                    return;
                };
                for letter in &letters {
                    if !mailer.post(letter).await {
                        crate::log_open(
                            crate::LogLevel::Warn,
                            "the mail relay did not confirm a mail about a change of address",
                        );
                    }
                }
            });
            json_response(shared, StatusCode::OK, value)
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
        shared.attach_operations(&mut hosts);
        shared.attach_removed(&mut hosts, None);
    } else {
        shared.attach_removed(&mut hosts, Some(&member.id));
    }
    polled_response(
        shared,
        accepts_gzip(headers),
        json!({
            "member": member.name,
            "workspace": fleet.team.workspace(),
            "logo": fleet.team.logo().map(accounts::Logo::path),
            "accounts": fleet.has_accounts(),
            "role": role,
            // The id Macs know this member by, so the page tells the member's own devices.
            "member_id": member.id,
            "device_views": fleet.team.device_views(&member.key),
            "manual_capture": fleet.team.capture_period(&member.key).is_some(),
            "max_build_bytes": library::build_limit(),
            "max_unpacked_build_bytes": library::unpacked_build_limit(shared),
            "max_recording_bytes": library::recording_limit(shared),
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
    let turn = shared.history.turn().await;
    let now = crate::fleet::now();
    // Points start at multiples of `step`; the last one holds the time now.
    let to = (now.div_euclid(step) + 1) * step;
    let from = to - span;
    let reader = shared.clone();
    let read = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let samples = reader.history.range(from, to, step)?;
        let recent = reader
            .history
            .hosts_since(now - reader.history.keep_seconds())?;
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
    let value = json!({
        "range": range,
        "from": from,
        "to": to,
        "step": step,
        "now": now,
        "hosts": hosts,
    });
    // Days of samples of many Macs are long enough to write and compress off the async threads.
    let gzip = accepts_gzip(request.headers());
    let writer = shared.clone();
    match tokio::task::spawn_blocking(move || polled_response(&writer, gzip, value)).await {
        Ok(response) => response,
        Err(failure) => unreadable(format!("writing the load history stopped: {failure}")),
    }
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

/// `GET /api/hosts/<host>/devices/<device>/preview`: a small still of a device no person holds,
/// from a Mac whose owner allows it. Whoever may open the Mac may ask.
async fn preview(shared: &Arc<Shared>, request: &Request<Incoming>) -> Response<Body> {
    use crate::fleet::NoPreview;
    let headers = request.headers().clone();
    let Some(member) = member(shared, &headers) else {
        return not_member(shared);
    };
    let named = request
        .uri()
        .path()
        .strip_prefix("/api/hosts/")
        .and_then(|rest| rest.strip_suffix("/preview"))
        .and_then(|rest| rest.split_once("/devices/"))
        .and_then(|(host, device)| Some((host.to_owned(), watch::device_id(device)?)));
    let Some((host, device)) = named else {
        return error(shared, StatusCode::NOT_FOUND, "Nothing here.");
    };
    match shared.screen_preview(&host, &device, &member).await {
        Ok(picture) => {
            let mut response = if unchanged(&headers, &picture.etag) {
                let mut response = Response::new(full(Bytes::new()));
                *response.status_mut() = StatusCode::NOT_MODIFIED;
                response
            } else {
                let mut response = Response::new(full(picture.jpeg.clone()));
                response
                    .headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
                response
            };
            let answer = response.headers_mut();
            if let Ok(etag) = HeaderValue::from_str(&picture.etag) {
                answer.insert(header::ETAG, etag);
            }
            answer.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            secure(shared, response)
        }
        Err(NoPreview::SignedOut) => not_member(shared),
        Err(NoPreview::Unknown) => error(
            shared,
            StatusCode::NOT_FOUND,
            "The fleet has no such device now.",
        ),
        Err(NoPreview::AutomationOnly) => error(
            shared,
            StatusCode::FORBIDDEN,
            shared.reserved(&host).sentence(),
        ),
        Err(NoPreview::NotNow) => error(
            shared,
            StatusCode::CONFLICT,
            "There is no preview of this device now.",
        ),
        Err(NoPreview::Busy) => error(
            shared,
            StatusCode::SERVICE_UNAVAILABLE,
            "The Mac is taking other previews. Try again.",
        ),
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
            shared.reserved(id).sentence(),
        );
    }
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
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
    if let Some(refusal) = not_json(shared, &request) {
        return match cookie.as_deref().and_then(|cookie| shared.member(cookie)) {
            Some(_) => refusal,
            None => not_member(shared),
        };
    }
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
            shared.reserved(id),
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
        let sender = peer.sender(request.headers());
        return socket(shared, request, id, &member, sender).await;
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

/// Whether the browser says it already has the answer with this `ETag`.
fn unchanged(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag)
}

fn static_file(headers: &HeaderMap, file: &crate::webpage::PageFile) -> Response<Body> {
    let accepted: Vec<&str> = headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    let variant = file.choose(&accepted);
    let mut response = if unchanged(headers, &variant.etag) {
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
                shared.reserved(id).sentence(),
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
    match tokio::time::timeout(host_reply_wait(shared), sender.send_request(request)).await {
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
    sender: proxy::Sender,
) -> Response<Body> {
    let Some(accept) = websocket_accept(request.headers()) else {
        return refusals::upgrade(
            shared,
            StatusCode::UPGRADE_REQUIRED,
            sender,
            request.uri().path(),
        );
    };
    if !same_origin(shared, request.headers()) {
        return refusals::origin(
            shared,
            request.headers(),
            sender,
            request.uri().path(),
            true,
        );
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
    let body = match tokio::time::timeout(host_reply_wait(shared), body).await {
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
            settings.insert(
                "fleetMaxRecordingBytes".into(),
                json!(library::recording_limit(shared)),
            );
            // Only the hub can advertise account-backed actions, `POST /api/hosts/<id>/qa` and
            // `/capture`. Without accounts it has none, whatever the Mac's own settings say.
            settings.remove("fleetQA");
            settings.remove("fleetCapture");
            settings.remove("fleetMember");
            if shared.fleet().has_accounts() {
                settings.insert("fleetQA".into(), true.into());
                settings.insert("fleetCapture".into(), true.into());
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

    #[tokio::test(start_paused = true)]
    async fn a_circuit_nobody_claims_in_time_is_a_gateway_timeout_and_forgotten() {
        use crate::history::History;
        use crate::store::StateDir;

        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path()).unwrap();
        let key = accounts::initialize(
            &state,
            "Test Admin",
            "admin@example.com",
            "correct horse battery staple",
        )
        .unwrap();
        let (record, _token) = crate::admin::add_host(&state, "Mac A").unwrap();
        let shared = Shared::new(
            state,
            History::open(folder.path(), crate::fleet::now()).unwrap(),
            crate::origin::OriginPolicy::new(None),
            HashSet::new(),
            None,
            Default::default(),
        )
        .unwrap();
        let shared = Arc::new(shared);
        let cookie = shared.open_session(key, accounts::LIFETIME, ACCOUNT_SESSIONS);
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        shared
            .connect_host(
                &record,
                sender,
                "test".into(),
                Default::default(),
                Default::default(),
                Default::default(),
            )
            .unwrap();

        let request = Request::get(format!("/h/{}/config.json", record.id))
            .header(header::HOST, "127.0.0.1:8080")
            .header(
                header::COOKIE,
                format!("{}={cookie}", shared.policy.cookie_name()),
            )
            .body(Empty::<Bytes>::new())
            .unwrap();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let hub = shared.clone();
        let service = hyper::service::service_fn(move |request| {
            handle(hub.clone(), request, IpAddr::from([127, 0, 0, 1]), false)
        });
        tokio::spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(server), service),
        );
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(client))
            .await
            .unwrap();
        tokio::spawn(connection);

        let started = tokio::time::Instant::now();
        let response = tokio::spawn(async move { sender.send_request(request).await.unwrap() });
        let Some(tether_hub_link::protocol::HubMessage::OpenCircuit { circuit }) =
            receiver.recv().await
        else {
            panic!("the hub did not ask the Mac for a circuit");
        };
        assert_eq!(
            response.await.unwrap().status(),
            StatusCode::GATEWAY_TIMEOUT
        );
        assert!(started.elapsed() >= tether_hub_link::protocol::CIRCUIT_CLAIM_TIMEOUT);
        assert!(matches!(
            shared.claim_circuit(&circuit, &record.id),
            Err(CircuitError::Unknown)
        ));
    }

    #[test]
    fn names_the_hubs_socket_in_the_page_policy() {
        let policy = page_policy(Some("wss://fleet.example.com".into()));
        assert!(policy.contains("connect-src 'self' wss://fleet.example.com;"));
        assert!(policy.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(policy.contains("frame-ancestors 'none'"));
        assert!(page_policy(None).contains("connect-src 'self';"));
    }

    #[test]
    fn an_administrator_token_needs_a_proxy_that_says_it_was_reached_over_https() {
        type Header = (&'static str, &'static str);
        const PROTO: &str = "x-forwarded-proto";
        const CLIENT: Header = ("x-forwarded-for", "192.0.2.4");
        fn ask(
            policy: &crate::origin::OriginPolicy,
            via: &Via,
            trusted: &HashSet<IpAddr>,
            host: &'static str,
            more: &[Header],
        ) -> Result<(), &'static str> {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_static(host));
            for &(name, value) in more {
                headers.append(
                    HeaderName::from_static(name),
                    HeaderValue::from_static(value),
                );
            }
            protected(policy, &headers, via, &via.peer(trusted))
        }
        let public = crate::origin::Origin::parse("https://fleet.example.com");
        assert!(public.is_some());
        let public = crate::origin::OriginPolicy::new(public);
        let local = crate::origin::OriginPolicy::new(None);
        let loopback = IpAddr::from([127, 0, 0, 1]);
        let listed = HashSet::from([loopback]);
        let nobody = HashSet::new();
        let name = "fleet.example.com";
        let plain = Via::Plain(loopback);

        // A trusted proxy, the tunnel, and a proxy on this computer that nobody listed.
        for (via, trusted) in [
            (&plain, &listed),
            (&Via::Tunnel, &nobody),
            (&plain, &nobody),
        ] {
            let ask = |more: &[Header]| ask(&public, via, trusted, name, more);
            assert_eq!(ask(&[(PROTO, "https")]), Ok(()));
            assert_eq!(ask(&[(PROTO, "HTTPS"), CLIENT]), Ok(()));
            assert_eq!(ask(&[]), Err(admin::UNSAID));
            assert_eq!(ask(&[CLIENT]), Err(admin::UNSAID));
            assert_eq!(ask(&[(PROTO, "http")]), Err(admin::UNPROTECTED));
            for more in [
                &[(PROTO, "http, https")][..],
                &[(PROTO, "https, https")],
                &[(PROTO, "")],
                &[(PROTO, "https"), (PROTO, "https")],
                &[(PROTO, "http"), (PROTO, "https")],
            ] {
                assert_eq!(ask(more), Err(admin::UNSAID), "{more:?}");
            }
        }

        // A program on this computer, with and without a public origin.
        for policy in [&public, &local] {
            for host in ["localhost:48640", "127.0.0.1:48640", "[::1]:48640"] {
                assert_eq!(ask(policy, &plain, &nobody, host, &[]), Ok(()));
                assert!(ask(policy, &plain, &nobody, host, &[CLIENT]).is_err());
            }
        }
        // Without a public origin there is no proxy whose word counts.
        let said = [(PROTO, "https")];
        for trusted in [&nobody, &listed] {
            let answer = ask(&local, &plain, trusted, "localhost", &said);
            assert_eq!(answer, Err(admin::UNPROTECTED));
        }
        // Whoever connects from elsewhere is no proxy of this hub, whatever they say.
        let far = Via::Plain(IpAddr::from([192, 0, 2, 7]));
        let answer = ask(&public, &far, &listed, name, &said);
        assert_eq!(answer, Err(admin::UNPROTECTED));
        // The hub's own HTTPS needs nobody's word.
        assert_eq!(
            ask(&public, &Via::Tls(loopback), &nobody, name, &[]),
            Ok(())
        );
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
    fn an_attachment_without_a_name_is_still_an_attachment() {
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
