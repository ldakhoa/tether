//! The answers to requests the hub refuses for their host, their origin or a missing WebSocket
//! upgrade, and the line it logs for each (see `crate::notices`).
//!
//! These usually mean that the hub or a proxy in front of it is set up wrong, so the answer says
//! what the hub received, what it expected and what to change. It names only what the request
//! carried and the hub's public origin, which anyone can know; the log line adds who sent it,
//! ahead of anything the request carried.

use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Response, StatusCode};

use super::proxy::{Peer, Sender};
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
    let sender = peer.sender(headers);
    // A trusted proxy is answered only for the public host: naming the loopback names as well
    // would tell its operator that the address it just sent is one the hub takes.
    let sentence = if let Some(public) = peer.only_host(&shared.policy) {
        let public = public.authority();
        // The proxy is what sends the wrong name, so its operator needs its address.
        let sender = if peer.through_tunnel() {
            sender.to_string()
        } else {
            format!("the trusted proxy {}", peer.address())
        };
        shared.notices.log(Kind::Host, || {
            format!(
                "refused a request from {sender} with HTTP 421 for {path}: its {name} header was {what}, but the hub answers its trusted proxies only to {public}; make the proxy pass that name on in Host or send it in X-Forwarded-Host, and check --public-origin"
            )
        });
        format!(
            "This hub answers requests that come through its proxy only to {public}, not to {what}. Make the proxy pass {public} on in the {name} header; if people open the hub at another address, start it with that address as its public origin (--public-origin)."
        )
    } else {
        let answers = shared.policy.answers_to();
        shared.notices.log(Kind::Host, || {
            format!(
                "refused a request from {sender} with HTTP 421 for {path}: its {name} header was {what}, but the hub answers to {answers}; check --public-origin, and that a proxy in front of the hub passes the public host name on"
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

/// HTTP 426 for a client older than the hub answers, or None. A client that does not say its
/// version is answered.
pub(super) fn client(shared: &Shared, headers: &HeaderMap) -> Option<Response<Body>> {
    use tether_hub_link::client::{CLIENT_HEADER, too_old};
    let required = shared.minimum_client?;
    let mut values = headers.get_all(CLIENT_HEADER).iter();
    let sent = match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    };
    too_old(sent, Some(required)).then(|| {
        super::json_response(
            shared,
            StatusCode::UPGRADE_REQUIRED,
            serde_json::json!({
                "error": format!("This hub needs client version {required} or later. Update the client."),
                "code": tether_hub_link::refusal::Code::ClientTooOld.word(),
                "requiredVersion": required,
            }),
        )
    })
}

/// HTTP 403 for a WebSocket upgrade (`websocket`) or a change whose `Origin` is not one of the
/// hub's own pages.
pub(super) fn origin(
    shared: &Shared,
    headers: &HeaderMap,
    sender: Sender,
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
            "refused a request from {sender} with HTTP 403 for {path}: it {what}, but the hub takes changes and WebSockets only from {expected}; check --public-origin, and that a proxy in front of the hub passes Origin on unchanged"
        )
    });
    error(shared, StatusCode::FORBIDDEN, &sentence)
}

/// The answer to a request for an address that takes only a WebSocket but that asked for no
/// upgrade, or not a complete one: `status` is 426 for the page's WebSocket and 400 for a Mac's.
pub(super) fn upgrade(
    shared: &Shared,
    status: StatusCode,
    sender: Sender,
    path: &str,
) -> Response<Body> {
    let path = shown(path.as_bytes());
    shared.notices.log(Kind::Upgrade, || {
        format!(
            "refused a request from {sender} with HTTP {} for {path}: it was not a WebSocket upgrade; a proxy in front of the hub must pass the Upgrade and Connection headers on",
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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn only_a_client_that_says_it_is_older_is_asked_to_update() {
        let folder = tempfile::tempdir().unwrap();
        let mut shared = Shared::new(
            crate::store::StateDir::open(folder.path()).unwrap(),
            crate::history::History::open(folder.path(), crate::fleet::now()).unwrap(),
            crate::origin::OriginPolicy::new(crate::origin::Origin::parse(
                "https://fleet.example.com",
            )),
            HashSet::new(),
            None,
            crate::fleet::FleetRules::default(),
        )
        .unwrap();
        let from = |version: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(
                tether_hub_link::client::CLIENT_HEADER,
                format!("tether-fleet/{version}").parse().unwrap(),
            );
            headers
        };
        // The hub as it is refuses nobody.
        assert!(client(&shared, &from("0.0.1")).is_none());
        shared.minimum_client = Some("2.0.0");
        for headers in [
            HeaderMap::new(),
            from("2.0.0"),
            from("10.0.0"),
            from("unknown"),
        ] {
            assert!(client(&shared, &headers).is_none(), "{headers:?}");
        }
        let answer = client(&shared, &from("1.9.0")).unwrap();
        assert_eq!(answer.status(), StatusCode::UPGRADE_REQUIRED);
        let body = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(http_body_util::BodyExt::collect(answer.into_body()))
            .unwrap()
            .to_bytes();
        let said: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            said,
            serde_json::json!({
                "error": "This hub needs client version 2.0.0 or later. Update the client.",
                "code": "client_too_old", "retryable": false, "requiredVersion": "2.0.0",
            })
        );
    }

    #[test]
    fn a_refused_origin_is_logged_with_the_client_behind_the_tunnel() {
        let folder = tempfile::tempdir().unwrap();
        let shared = Shared::new(
            crate::store::StateDir::open(folder.path()).unwrap(),
            crate::history::History::open(folder.path(), crate::fleet::now()).unwrap(),
            crate::origin::OriginPolicy::new(crate::origin::Origin::parse(
                "https://fleet.example.com",
            )),
            HashSet::new(),
            None,
            crate::fleet::FleetRules::default(),
        )
        .unwrap();
        let trusted = HashSet::new();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "192.0.2.7".parse().unwrap());
        headers.insert(
            header::ORIGIN,
            "https://elsewhere.example.com".parse().unwrap(),
        );
        let sender = Peer::tunnel(&trusted).sender(&headers);
        let (answer, lines) =
            crate::capture_log(|| origin(&shared, &headers, sender, "/api/account", false));
        assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "refused a request from 192.0.2.7 through the tunnel with HTTP 403 for /api/account"
            ),
            "{}",
            lines[0]
        );
    }

    /// `installed: false` rests on these sentences: each must be one this hub says before it
    /// sends a build.
    #[test]
    fn the_hub_says_every_sentence_that_means_nothing_was_installed() {
        let devices = concat!(include_str!("devices.rs"), include_str!("devices/runs.rs"));
        for sentence in tether_hub_link::agent::INSTALL_NOT_SENT {
            assert!(devices.contains(&format!("\"{sentence}\"")), "{sentence}");
        }
    }
}
