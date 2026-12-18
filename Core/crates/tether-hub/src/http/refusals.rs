//! The answers to requests the hub refuses for their host, their origin or a missing WebSocket
//! upgrade, and the line it logs for each (see `crate::notices`).
//!
//! These usually mean that the hub or a proxy in front of it is set up wrong, so the answer says
//! what the hub received, what it expected and what to change. It names only what the request
//! carried and the hub's public origin, which anyone can know; the log line adds who sent it,
//! ahead of anything the request carried.

use std::net::IpAddr;

use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Response, StatusCode};

use super::proxy::Peer;
use super::{Body, Shared, error};
use crate::notices::{Kind, shown};

/// One request header, as it may appear in an answer or a log line.
enum Received {
    Missing,
    Several,
    One(String),
}

impl Received {
    fn of(headers: &HeaderMap, name: &HeaderName) -> Self {
        let mut values = headers.get_all(name).iter();
        match (values.next(), values.next()) {
            (None, _) => Self::Missing,
            (Some(_), Some(_)) => Self::Several,
            (Some(value), None) => Self::One(shown(value.as_bytes())),
        }
    }
}

/// HTTP 421 for a request whose `header` (`Host`, or `X-Forwarded-Host` from a trusted proxy)
/// names a host the hub does not answer `peer` to.
pub(super) fn host(
    shared: &Shared,
    headers: &HeaderMap,
    header: &HeaderName,
    peer: &Peer,
    path: &str,
) -> Response<Body> {
    let name = if *header == header::HOST {
        "Host"
    } else {
        "X-Forwarded-Host"
    };
    let what = match Received::of(headers, header) {
        Received::One(value) => format!("“{value}”"),
        Received::Missing => format!("a request without a {name} header"),
        Received::Several => format!("a request with several {name} headers"),
    };
    let path = shown(path.as_bytes());
    let address = peer.address();
    // A trusted proxy is answered only for the public host: naming the loopback names as well
    // would tell its operator that the address it just sent is one the hub takes.
    let sentence = if let Some(public) = peer.only_host(&shared.policy) {
        let public = public.authority();
        shared.notices.log(Kind::Host, || {
            format!(
                "refused a request from the trusted proxy {address} with HTTP 421 for {path}: its {name} header was {what}, but the hub answers its trusted proxies only to {public}; make the proxy pass that name on in Host or send it in X-Forwarded-Host, and check --public-origin"
            )
        });
        format!(
            "This hub answers requests that come through its proxy only to {public}, not to {what}. Make the proxy pass {public} on in the {name} header; if people open the hub at another address, start it with that address as its public origin (--public-origin)."
        )
    } else {
        let answers = shared.policy.answers_to();
        shared.notices.log(Kind::Host, || {
            format!(
                "refused a request from {address} with HTTP 421 for {path}: its {name} header was {what}, but the hub answers to {answers}; check --public-origin, and that a proxy in front of the hub passes the public host name on"
            )
        });
        match shared.policy.public() {
            Some(public) => format!(
                "This hub answers to {answers}, not to {what}. If people open the hub at another address, start it with that address as its public origin (--public-origin); if a proxy is in front of the hub, make it pass {} on in the {name} header.",
                public.authority()
            ),
            None => format!(
                "This hub answers to {answers}, not to {what}. To open it at another address, put a proxy that serves HTTPS in front of it and start it with that address as its public origin (--public-origin)."
            ),
        }
    };
    error(shared, StatusCode::MISDIRECTED_REQUEST, &sentence)
}

/// HTTP 403 for a WebSocket upgrade (`websocket`) or a change whose `Origin` is not one of the
/// hub's own pages.
pub(super) fn origin(
    shared: &Shared,
    headers: &HeaderMap,
    peer: IpAddr,
    path: &str,
    websocket: bool,
) -> Response<Body> {
    let host = super::header_text(headers, &header::HOST).unwrap_or_default();
    let expected = shared.policy.expected_origins(host).join(" or ");
    let what = match Received::of(headers, &header::ORIGIN) {
        Received::One(value) => format!("came from “{value}”"),
        Received::Missing => "had no Origin header".to_owned(),
        Received::Several => "had several Origin headers".to_owned(),
    };
    let start = if websocket {
        "A WebSocket must come from the hub's own pages"
    } else {
        "This request must come from the hub's own page"
    };
    let sentence = format!(
        "{start}, {expected}; this one {what}. If a proxy is in front of the hub, make it pass the browser's Origin header on unchanged."
    );
    let path = shown(path.as_bytes());
    shared.notices.log(Kind::Origin, || {
        format!(
            "refused a request from {peer} with HTTP 403 for {path}: it {what}, but the hub takes changes and WebSockets only from {expected}; check --public-origin, and that a proxy in front of the hub passes Origin on unchanged"
        )
    });
    error(shared, StatusCode::FORBIDDEN, &sentence)
}

/// The answer to a request for an address that takes only a WebSocket but that asked for no
/// upgrade, or not a complete one: `status` is 426 for the page's WebSocket and 400 for a Mac's.
pub(super) fn upgrade(
    shared: &Shared,
    status: StatusCode,
    peer: IpAddr,
    path: &str,
) -> Response<Body> {
    let path = shown(path.as_bytes());
    shared.notices.log(Kind::Upgrade, || {
        format!(
            "refused a request from {peer} with HTTP {} for {path}: it was not a WebSocket upgrade; a proxy in front of the hub must pass the Upgrade and Connection headers on",
            status.as_u16()
        )
    });
    let mut response = error(
        shared,
        status,
        "This address takes a WebSocket, and this request was not a WebSocket upgrade. If a proxy is in front of the hub, make it pass WebSocket upgrades on (the Upgrade and Connection headers).",
    );
    if status == StatusCode::UPGRADE_REQUIRED {
        response
            .headers_mut()
            .insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    response
}
