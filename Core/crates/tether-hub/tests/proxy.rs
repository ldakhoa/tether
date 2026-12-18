mod support;

use http::StatusCode;
use serde_json::json;
use support::{Answer, Fleet, PageServer, StandIn};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{WebSocketStream, client_async};

const PUBLIC: &str = "https://fleet.example.com:8443";
const HOST: &str = "fleet.example.com:8443";
const BACKEND: &str = "hub:48640";

async fn behind_proxy(name: &str, public: Option<&str>) -> Fleet {
    Fleet::start_with_page(name, |config| {
        config.public_origin = public.map(str::to_owned);
        config.trusted_proxies =
            ["127.0.0.1".parse().unwrap(), "192.0.2.4".parse().unwrap()].into();
    })
    .await
}

#[tokio::test]
async fn a_trusted_loopback_peer_never_gets_local_setup() {
    let fleet = behind_proxy("proxy-setup", None).await;
    let origin = fleet.origin();
    let setup = json!({
        "action": "setup", "name": "Admin", "email": "admin@example.com", "password": "example password"
    });
    for forwarded in [None, Some("::1"), Some("127.0.0.1"), Some("invalid")] {
        let mut headers = vec![("origin", origin.as_str())];
        if let Some(value) = forwarded {
            headers.push(("x-forwarded-for", value));
        }
        let account = fleet.send("GET", "/api/account", &headers, "").await;
        assert_eq!(account.status, StatusCode::OK);
        assert_eq!(account.json()["setup"], false);
        let attempt = fleet
            .send("POST", "/api/account", &headers, setup.to_string())
            .await;
        assert_eq!(attempt.status, StatusCode::FORBIDDEN);
    }
}

async fn failed_sign_in(fleet: &Fleet, forwarded: &str) -> Answer {
    fleet
        .send(
            "POST",
            "/api/account",
            &[("host", HOST), ("origin", PUBLIC), ("x-forwarded-for", forwarded)],
            json!({"action":"sign_in", "email":"unknown@example.com", "password":"incorrect password"}).to_string(),
        )
        .await
}

#[tokio::test]
async fn sign_in_delays_follow_the_first_untrusted_address_from_the_right() {
    let fleet = behind_proxy("proxy-lockout", Some(PUBLIC)).await;
    for number in 1..=5 {
        let chain = format!("198.51.100.{number}, 2001:db8::2, 192.0.2.4");
        assert_eq!(
            failed_sign_in(&fleet, &chain).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let blocked = failed_sign_in(&fleet, "2001:db8::2").await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(blocked.header("retry-after").is_some());
    // An IPv6 client counts by its /64, so another address in it waits as well.
    let neighbor = failed_sign_in(&fleet, "2001:db8::3, 192.0.2.4").await;
    assert_eq!(neighbor.status, StatusCode::TOO_MANY_REQUESTS);
    let other = failed_sign_in(&fleet, "2001:db8:0:1::3, 192.0.2.4").await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn untrusted_clients_cannot_rotate_addresses_or_override_host() {
    let fleet = Fleet::start_with_page("untrusted-client", |config| {
        config.public_origin = Some(PUBLIC.into());
        config.trusted_proxies.insert("192.0.2.4".parse().unwrap());
    })
    .await;
    for number in 1..=5 {
        let forged = format!("198.51.100.{number}, 192.0.2.4");
        assert_eq!(
            failed_sign_in(&fleet, &forged).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let blocked = failed_sign_in(&fleet, "203.0.113.1").await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    let forged = fleet
        .send(
            "GET",
            "/",
            &[("host", BACKEND), ("x-forwarded-host", HOST)],
            "",
        )
        .await;
    assert_eq!(forged.status, StatusCode::MISDIRECTED_REQUEST);
}

#[tokio::test]
async fn a_proxy_must_pass_one_matching_public_authority() {
    let fleet = behind_proxy("proxy-host", Some(PUBLIC)).await;
    let preserved = fleet.send("GET", "/", &[("host", HOST)], "").await;
    assert_eq!(preserved.status, StatusCode::OK);
    for headers in [
        vec![("host", BACKEND)],
        vec![("host", BACKEND), ("x-forwarded-host", "localhost")],
        vec![("host", BACKEND), ("x-forwarded-host", "fleet.example.com")],
        vec![
            ("host", BACKEND),
            ("x-forwarded-host", "fleet.example.com:443"),
        ],
        vec![
            ("host", BACKEND),
            ("x-forwarded-host", "other.example.com:8443"),
        ],
        vec![("host", BACKEND), ("x-forwarded-host", PUBLIC)],
        vec![
            ("host", BACKEND),
            ("x-forwarded-host", HOST),
            ("x-forwarded-host", HOST),
        ],
        vec![
            ("host", HOST),
            (
                "x-forwarded-host",
                "evil.example.com, fleet.example.com:8443",
            ),
        ],
    ] {
        let answer = fleet.send("GET", "/", &headers, "").await;
        assert_eq!(
            answer.status,
            StatusCode::MISDIRECTED_REQUEST,
            "{headers:?}"
        );
        // The answer names the public host and the header that did not match it, and not the
        // loopback names, which the hub does not take from its proxy.
        let said = answer.json()["error"].as_str().unwrap().to_owned();
        assert!(
            said.starts_with(
                "This hub answers requests that come through its proxy only to fleet.example.com:8443, not to "
            ),
            "{said}"
        );
        assert!(!said.contains("[::1]"), "{said}");
        let header = if headers.iter().any(|(name, _)| *name == "x-forwarded-host") {
            "X-Forwarded-Host"
        } else {
            "Host"
        };
        assert!(said.contains(&format!("in the {header} header")), "{said}");
    }
}

async fn socket(
    fleet: &Fleet,
    cookie: &str,
    origin: &str,
) -> Result<WebSocketStream<TcpStream>, WsError> {
    let stream = TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{BACKEND}/h/studio-mac/ws")
        .into_client_request()
        .unwrap();
    let headers = request.headers_mut();
    headers.insert("origin", origin.parse().unwrap());
    headers.insert("cookie", cookie.parse().unwrap());
    headers.insert("x-forwarded-host", HOST.parse().unwrap());
    client_async(request, stream)
        .await
        .map(|(socket, _)| socket)
}

#[tokio::test]
async fn rewritten_hosts_keep_the_public_origin_for_posts_cookies_csp_and_websockets() {
    let fleet = behind_proxy("proxy-origin", Some(PUBLIC)).await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let secret = json!({"secret":fleet.invite}).to_string();
    let join = fleet
        .send(
            "POST",
            "/api/join",
            &[
                ("host", BACKEND),
                ("x-forwarded-host", HOST),
                ("origin", PUBLIC),
            ],
            secret.clone(),
        )
        .await;
    assert_eq!(join.status, StatusCode::OK);
    let set_cookie = join.header("set-cookie").unwrap();
    assert!(set_cookie.starts_with("__Host-tether-hub=") && set_cookie.contains("; Secure"));
    let cookie = set_cookie.split(';').next().unwrap();
    let page = fleet
        .send(
            "GET",
            "/h/studio-mac/",
            &[
                ("host", BACKEND),
                ("x-forwarded-host", HOST),
                ("cookie", cookie),
            ],
            "",
        )
        .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.header("content-security-policy")
            .unwrap()
            .contains("wss://fleet.example.com:8443")
    );
    for (chain, profile) in [
        ("192.168.1.5, 192.0.2.4", "local"),
        ("127.0.0.1, 198.51.100.9, 192.0.2.4", "external"),
        ("100.64.0.1", "external"),
        ("invalid", "external"),
    ] {
        let config = fleet
            .send(
                "GET",
                "/h/studio-mac/config.json",
                &[
                    ("host", BACKEND),
                    ("x-forwarded-host", HOST),
                    ("cookie", cookie),
                    ("x-forwarded-for", chain),
                ],
                "",
            )
            .await;
        assert_eq!(config.status, StatusCode::OK);
        let settings = config.json();
        assert_eq!(settings["fleetVideoLink"], profile);
        assert!(!settings.to_string().contains(chain));
    }
    for origin in [
        "http://localhost:48640",
        "https://other.example.com:8443",
        "https://fleet.example.com",
    ] {
        let denied = fleet
            .send(
                "POST",
                "/api/join",
                &[
                    ("host", "localhost:48640"),
                    ("x-forwarded-host", HOST),
                    ("origin", origin),
                ],
                secret.clone(),
            )
            .await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        match socket(&fleet, cookie, origin).await {
            Err(WsError::Http(response)) => assert_eq!(response.status(), StatusCode::FORBIDDEN),
            other => panic!("{origin}: {other:?}"),
        }
    }
    let mut accepted = socket(&fleet, cookie, PUBLIC).await.unwrap();
    accepted.close(None).await.unwrap();
}
