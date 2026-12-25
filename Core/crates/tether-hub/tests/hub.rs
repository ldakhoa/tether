//! The hub, its connector and stand-in Macs together, in one process.

mod support;

use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::StatusCode;
use support::*;
use tether_hub_link::LinkStatus;
use tether_hub_link::protocol::{
    CIRCUIT_PATH_PREFIX, CONTROL_PATH, HostMessage, HubMessage, PROTOCOL_VERSION,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{WebSocketStream, client_async};

fn pseudo_random(length: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

#[tokio::test]
async fn lists_macs_and_devices_to_members_only() {
    let fleet = Fleet::start("listing").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    fleet.add_mac("Spare Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;

    let anonymous = fleet.send("GET", "/api/fleet", &[], Bytes::new()).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    let cookie = fleet.join().await;
    let mut hosts = serde_json::Value::Null;
    eventually("the devices are reported", async || {
        let answer = fleet.get("/api/fleet", &cookie).await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.json()["member"], "Test team");
        hosts = answer.json()["hosts"].clone();
        hosts[0]["devices"]
            .as_array()
            .is_some_and(|d| !d.is_empty())
    })
    .await;
    assert_eq!(hosts[0]["id"], "studio-mac");
    assert_eq!(hosts[0]["name"], "Studio Mac");
    assert_eq!(hosts[0]["connected"], true);
    assert_eq!(hosts[0]["devices"][0]["name"], "Test iPhone");
    assert_eq!(hosts[0]["devices"][0]["platform"], "iOS");
    assert_eq!(hosts[1]["id"], "spare-mac");
    assert_eq!(hosts[1]["connected"], false);

    // The hub's own pages carry its policy.
    let page = fleet.send("GET", "/", &[], Bytes::new()).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.header("content-security-policy")
            .unwrap()
            .contains("default-src 'none'")
    );
    assert_eq!(page.header("x-frame-options").unwrap(), "DENY");
}

/// The headers the hub's own answers carry. Anything else a member receives would have come
/// from a Mac.
const HUB_HEADERS: [&str; 15] = [
    "content-type",
    "content-length",
    "content-encoding",
    "cache-control",
    "etag",
    "vary",
    "content-security-policy",
    "x-content-type-options",
    "referrer-policy",
    "x-frame-options",
    "cross-origin-opener-policy",
    "cross-origin-resource-policy",
    "date",
    "allow",
    "location",
];

/// Asserts that an answer carries only headers of the hub's choosing, `extra` included.
fn only_hub_headers(answer: &Answer, extra: &[&str]) {
    for name in answer.headers.keys() {
        assert!(
            HUB_HEADERS.contains(&name.as_str()) || extra.contains(&name.as_str()),
            "{name}: {:?}",
            answer.headers.get(name)
        );
    }
    let policy = answer.header("content-security-policy").unwrap();
    assert!(
        !policy.contains("unsafe-inline") && !policy.contains('*'),
        "{policy}"
    );
}

#[tokio::test]
async fn dashboard_loads_only_its_public_files_under_the_hub_policy() {
    let fleet = Fleet::start_with_page("dashboard", |config| {
        let folder = config.web_root.as_ref().unwrap().join("dashboard");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("ui.js"), "script").unwrap();
        std::fs::write(folder.join("theme.js"), "theme").unwrap();
        std::fs::write(folder.join("selectorReview.js"), "review").unwrap();
        std::fs::write(folder.join("ui.js.br"), "compressed").unwrap();
        std::fs::write(folder.join("ui.css"), "style").unwrap();
        std::fs::write(folder.join("THIRD-PARTY-LICENSES.txt"), "credits").unwrap();
        std::fs::write(folder.join("other.js"), "other").unwrap();
    })
    .await;
    for path in [
        "/",
        "/join",
        "/account",
        "/setup",
        "/accept",
        "/reset",
        "/confirm-email",
        "/cli-login",
        "/watch",
    ] {
        let answer = fleet.send("GET", path, &[], Bytes::new()).await;
        only_hub_headers(&answer, &[]);
        let policy = answer.header("content-security-policy").unwrap();
        assert!(!policy.contains("wasm-unsafe-eval"));
        let html = answer.text();
        assert!(html.find("/dashboard/theme.js").unwrap() < html.find("/dashboard/ui.js").unwrap());
        assert!(html.find("/dashboard/theme.js").unwrap() < html.find("</head>").unwrap());
        assert!(answer.text().contains("/dashboard/ui.css"), "{path}");
        assert!(answer.text().contains("/fleet-icon.png"), "{path}");
        if path == "/watch" {
            assert!(policy.contains(&format!("connect-src 'self' ws://{}", fleet.host())));
            assert!(!answer.text().contains("/fleet.js"));
        }
    }
    for (path, kind, text) in [
        ("ui.js", "text/javascript", "script"),
        ("theme.js", "text/javascript", "theme"),
        ("selectorReview.js", "text/javascript", "review"),
        ("ui.css", "text/css", "style"),
        ("THIRD-PARTY-LICENSES.txt", "text/plain", "credits"),
    ] {
        let path = format!("/dashboard/{path}");
        let answer = fleet.send("GET", &path, &[], Bytes::new()).await;
        only_hub_headers(&answer, &[]);
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.text(), text);
        assert!(answer.header("content-type").unwrap().starts_with(kind));
        assert_eq!(answer.header("cache-control").unwrap(), "no-cache");
        let etag = answer.header("etag").unwrap();
        let cached = fleet
            .send("GET", &path, &[("if-none-match", &etag)], Bytes::new())
            .await;
        assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
        assert!(cached.body.is_empty());
    }
    let compressed = fleet
        .send(
            "GET",
            "/dashboard/ui.js",
            &[("accept-encoding", "br")],
            Bytes::new(),
        )
        .await;
    assert_eq!(compressed.text(), "compressed");
    assert_eq!(compressed.header("content-encoding").unwrap(), "br");
    assert_eq!(compressed.header("vary").unwrap(), "Accept-Encoding");
    for path in ["/dashboard/other.js", "/dashboard/ui.js.br", "/dashboard/"] {
        let answer = fleet.send("GET", path, &[], Bytes::new()).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn dashboard_retains_the_builtin_page_without_a_complete_bundle() {
    let partial = Fleet::start_with_page("partial-dashboard", |config| {
        let folder = config.web_root.as_ref().unwrap().join("dashboard");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("ui.js"), "script").unwrap();
    })
    .await;
    for fleet in [partial, Fleet::start_without_page("no-dashboard").await] {
        let icon = fleet
            .send("GET", "/fleet-icon.png", &[], Bytes::new())
            .await;
        only_hub_headers(&icon, &[]);
        assert_eq!(icon.status, StatusCode::OK);
        assert_eq!(icon.header("content-type").as_deref(), Some("image/png"));
        assert_eq!(icon.body.as_ref(), include_bytes!("../web/fleet-icon.png"));
        let head = fleet
            .send("HEAD", "/fleet-icon.png", &[], Bytes::new())
            .await;
        assert_eq!(head.status, StatusCode::OK);
        assert!(head.body.is_empty());
        for (path, script) in [
            ("/", "/fleet.js"),
            ("/account", "/account.js"),
            ("/watch", "/watch.js"),
        ] {
            let answer = fleet.send("GET", path, &[], Bytes::new()).await;
            assert_eq!(answer.status, StatusCode::OK);
            assert!(answer.text().contains(script));
            assert!(answer.text().contains("/fleet-icon.png"));
            assert!(!answer.text().contains("/dashboard/"));
        }
    }
}

#[tokio::test]
async fn revalidates_its_own_scripts_style_and_icon_and_compresses_the_text() {
    use std::io::Read as _;

    let fleet = Fleet::start_without_page("built-in-files").await;
    for (path, compressed) in [
        ("/fleet.js", true),
        ("/account.js", true),
        ("/library.js", true),
        ("/runs.js", true),
        ("/watch.js", true),
        ("/fleet.css", true),
        ("/fleet-icon.png", false),
    ] {
        let plain = fleet.send("GET", path, &[], Bytes::new()).await;
        let zipped = fleet
            .send("GET", path, &[("accept-encoding", "gzip")], Bytes::new())
            .await;
        let refused = fleet
            .send(
                "GET",
                path,
                &[("accept-encoding", "gzip;q=0")],
                Bytes::new(),
            )
            .await;
        for answer in [&plain, &zipped, &refused] {
            assert_eq!(answer.status, StatusCode::OK, "{path}");
            only_hub_headers(answer, &[]);
            assert_eq!(answer.header("cache-control").unwrap(), "no-cache");
            assert_eq!(
                answer.header("vary").as_deref(),
                compressed.then_some("Accept-Encoding"),
                "{path}"
            );
        }
        assert_eq!(plain.header("content-encoding"), None, "{path}");
        assert_eq!(refused.header("content-encoding"), None, "{path}");
        assert_eq!(refused.body, plain.body, "{path}");
        if compressed {
            assert_eq!(zipped.header("content-encoding").unwrap(), "gzip");
            let mut decoded = Vec::new();
            flate2::read::GzDecoder::new(zipped.body.as_ref())
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, plain.body, "{path}");
            assert_ne!(zipped.header("etag"), plain.header("etag"), "{path}");
        } else {
            assert_eq!(zipped.header("content-encoding"), None, "{path}");
            assert_eq!(zipped.body, plain.body, "{path}");
        }
        for (encoding, answer) in [("identity", &plain), ("gzip", &zipped)] {
            let etag = answer.header("etag").unwrap();
            let unchanged = fleet
                .send(
                    "GET",
                    path,
                    &[("accept-encoding", encoding), ("if-none-match", &etag)],
                    Bytes::new(),
                )
                .await;
            assert_eq!(unchanged.status, StatusCode::NOT_MODIFIED, "{path}");
            assert!(unchanged.body.is_empty(), "{path}");
            only_hub_headers(&unchanged, &[]);
            for name in [
                "etag",
                "vary",
                "cache-control",
                "content-security-policy",
                "x-content-type-options",
                "referrer-policy",
                "x-frame-options",
                "cross-origin-opener-policy",
                "cross-origin-resource-policy",
            ] {
                assert_eq!(unchanged.header(name), answer.header(name), "{path} {name}");
            }
        }
    }
    let html = fleet.send("GET", "/", &[], Bytes::new()).await;
    assert_eq!(html.header("cache-control").unwrap(), "no-store");
    assert_eq!(html.header("etag"), None);
}

#[tokio::test]
async fn a_browser_without_a_sign_in_that_opens_a_device_link_gets_a_page_to_join() {
    let fleet = Fleet::start("device-link-join").await;
    let browser = [("accept", "text/html")];
    let answer = fleet
        .send("GET", "/h/studio-mac/?device=A", &browser, Bytes::new())
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert!(
        answer
            .header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    let html = answer.text();
    assert!(html.contains("<h1>Join This Fleet</h1>"), "{html}");
    assert!(
        html.contains("Open the invite link you were given"),
        "{html}"
    );
    assert!(
        html.contains("href=\"/\">Go to the Fleet Page</a>"),
        "{html}"
    );
    assert!(html.contains("href=\"/fleet.css\""), "{html}");
    assert!(!html.contains("<script"), "{html}");
    only_hub_headers(&answer, &[]);
}

#[tokio::test]
async fn a_browser_that_opens_a_missing_address_gets_a_page_and_other_callers_get_json() {
    let fleet = Fleet::start("missing-address").await;
    let cookie = fleet.join().await;
    let browser = [
        ("cookie", cookie.as_str()),
        ("accept", "text/html,application/xhtml+xml;q=0.9,*/*;q=0.8"),
    ];

    // A browser opening a Mac that is not in the fleet, or a path that is not here, sees a page
    // that leads back to Devices, under the hub's policy.
    for (path, title) in [
        ("/h/nobody/", "No such Mac"),
        ("/h/nobody/index.html", "No such Mac"),
        ("/h/", "Page not found"),
        ("/nothing/here", "Page not found"),
    ] {
        let answer = fleet.send("GET", path, &browser, Bytes::new()).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(
            answer
                .header("content-type")
                .unwrap()
                .starts_with("text/html"),
            "{path}"
        );
        let html = answer.text();
        assert!(html.contains(title), "{path}: {html}");
        assert!(html.contains("href=\"/#macs\""), "{path}");
        assert!(!html.contains("<script"), "{path}");
        only_hub_headers(&answer, &[]);
    }

    // Without a request for a page, the answer stays JSON with the same sentence.
    for (path, accept) in [
        ("/h/nobody/", None),
        ("/h/nobody/", Some("application/json")),
        ("/nothing/here", None),
        ("/nothing/here", Some("*/*")),
    ] {
        let mut headers = vec![("cookie", cookie.as_str())];
        headers.extend(accept.map(|accept| ("accept", accept)));
        let answer = fleet.send("GET", path, &headers, Bytes::new()).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        assert!(answer.json()["error"].is_string(), "{path}");
        only_hub_headers(&answer, &[]);
    }

    // A request that changes something never gets a page.
    let post = fleet
        .send(
            "POST",
            "/nothing/here",
            &[
                ("accept", "text/html"),
                ("cookie", &cookie),
                ("origin", &fleet.origin()),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(post.status, StatusCode::NOT_FOUND);
    assert!(post.json()["error"].is_string());
}

#[tokio::test]
async fn serves_its_own_page_whatever_the_mac_sends() {
    let fleet = Fleet::start("own-page").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    let before = page.count();

    // The page and its files are the hub's, byte for byte, under the page's policy with the
    // hub's own WebSocket source.
    for path in [
        "/h/studio-mac/",
        "/h/studio-mac/index.html",
        "/h/studio-mac/?device=A",
    ] {
        let answer = fleet.get(path, &cookie).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}");
        assert_eq!(answer.body, INDEX.as_bytes(), "{path}");
        assert_eq!(
            answer.header("content-type").unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(answer.header("cache-control").unwrap(), "no-cache");
        assert_eq!(
            answer.header("content-security-policy").unwrap(),
            tether_hub::page_policy(Some(format!("ws://{}", fleet.host())))
        );
        assert_eq!(answer.header("x-frame-options").unwrap(), "DENY");
        only_hub_headers(&answer, &[]);
    }
    let script = fleet
        .get("/h/studio-mac/assets/index-AbC123.js", &cookie)
        .await;
    assert_eq!(script.status, StatusCode::OK);
    assert_eq!(script.body, SCRIPT.as_bytes());
    assert_eq!(
        script.header("content-type").unwrap(),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        script.header("cache-control").unwrap(),
        "private, max-age=31536000, immutable"
    );

    // The compressed copy for a browser that takes it, revalidation, and HEAD.
    let brotli = fleet
        .send(
            "GET",
            "/h/studio-mac/",
            &[
                ("cookie", &cookie),
                ("accept-encoding", "gzip, deflate, br"),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(brotli.body, INDEX_BROTLI);
    assert_eq!(brotli.header("content-encoding").unwrap(), "br");
    assert_eq!(brotli.header("vary").unwrap(), "Accept-Encoding");
    let plain = fleet.get("/h/studio-mac/", &cookie).await;
    let etag = plain.header("etag").unwrap();
    assert_ne!(etag, brotli.header("etag").unwrap());
    let unchanged = fleet
        .send(
            "GET",
            "/h/studio-mac/",
            &[("cookie", &cookie), ("if-none-match", &etag)],
            Bytes::new(),
        )
        .await;
    assert_eq!(unchanged.status, StatusCode::NOT_MODIFIED);
    assert!(unchanged.body.is_empty());
    assert_eq!(unchanged.header("etag").unwrap(), etag);
    let changed = fleet
        .send(
            "GET",
            "/h/studio-mac/",
            &[("cookie", &cookie), ("if-none-match", "\"something-else\"")],
            Bytes::new(),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    let head = fleet
        .send(
            "HEAD",
            "/h/studio-mac/",
            &[("cookie", &cookie)],
            Bytes::new(),
        )
        .await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    assert_eq!(
        head.header("content-length").unwrap(),
        INDEX.len().to_string()
    );

    // Anything else under a Mac's address is a 404 that never reaches the Mac, whatever it is.
    for path in [
        "/h/studio-mac/steal.html",
        "/h/studio-mac/favicon.ico",
        "/h/studio-mac/assets/",
        "/h/studio-mac/assets/missing.js",
        "/h/studio-mac/index.html.br",
        "/h/studio-mac/../x",
        "/h/studio-mac/a/%2e%2e/b",
        "/h/studio-mac/a%2fb",
        "/h/studio-mac/config.json/x",
        "/h/studio-mac/ws/x",
        "/h/studio-mac/downloads/short",
        "/h/studio-mac/downloads/",
    ] {
        let answer = fleet.get(path, &cookie).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
        only_hub_headers(&answer, &[]);
    }
    let post = fleet
        .send(
            "POST",
            "/h/studio-mac/config.json",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            Bytes::new(),
        )
        .await;
    assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);
    // A WebSocket address asked without a WebSocket.
    let plain = fleet.get("/h/studio-mac/ws", &cookie).await;
    assert_eq!(plain.status, StatusCode::UPGRADE_REQUIRED);
    assert!(
        plain.text().contains("pass WebSocket upgrades on"),
        "{}",
        plain.text()
    );
    assert_eq!(page.count(), before, "the Mac saw a request");

    // `/h/<id>` gains its slash; a Mac not in the fleet has no address.
    let bare = fleet.get("/h/studio-mac?device=A", &cookie).await;
    assert_eq!(bare.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(bare.header("location").unwrap(), "/h/studio-mac/?device=A");
    assert_eq!(
        fleet.get("/h/nobody/", &cookie).await.status,
        StatusCode::NOT_FOUND
    );
    // `/h/` names no Mac: not found at once, not sent on to `/h//`.
    for path in ["/h/", "/h//"] {
        let response = fleet.get(path, &cookie).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert!(response.header("location").is_none(), "{path}");
    }
    // And none of it for someone who has not joined.
    let stranger = fleet.send("GET", "/h/studio-mac/", &[], Bytes::new()).await;
    assert_eq!(stranger.status, StatusCode::UNAUTHORIZED);
    assert!(!stranger.text().contains("<script"));
}

#[tokio::test]
async fn passes_on_only_its_own_copy_of_a_macs_settings() {
    let fleet = Fleet::start("settings").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let answer = fleet
        .send(
            "GET",
            "/h/studio-mac/config.json?x=1",
            &[
                ("cookie", &cookie),
                ("authorization", "Bearer something"),
                ("x-forwarded-for", "192.0.2.4"),
                ("accept-encoding", "gzip"),
                ("if-none-match", "\"x\""),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let settings = answer.json();
    assert_eq!(settings["hostId"], "host-a");
    assert_eq!(settings["versions"]["max"], 7);
    // The page learns it is the hub's copy, whatever the Mac says.
    assert_eq!(settings["fleetHub"], true);
    assert!(settings.get("fleetQA").is_none());
    assert!(settings.get("fleetCapture").is_none());
    assert_eq!(settings["fleetVideoLink"], "local");
    // The default `recording-limit`, 512 MiB.
    assert_eq!(settings["fleetMaxRecordingBytes"], 512 * 1024 * 1024);
    assert_eq!(answer.body, settings.to_string().as_bytes());
    assert_eq!(answer.header("content-type").unwrap(), "application/json");
    assert_eq!(answer.header("x-content-type-options").unwrap(), "nosniff");
    assert!(
        answer
            .header("content-security-policy")
            .unwrap()
            .starts_with("default-src 'none'")
    );
    only_hub_headers(&answer, &[]);

    // The Mac is asked for its settings alone, with nothing of the member's request.
    let seen = page.last();
    assert_eq!(seen.path, "/config.json");
    assert_eq!(seen.headers["host"], "localhost");
    for name in [
        "cookie",
        "authorization",
        "x-forwarded-for",
        "accept-encoding",
        "if-none-match",
        "origin",
    ] {
        assert!(!seen.headers.contains_key(name), "{name}");
    }

    // The same object sent as HTML is still only data.
    page.answer_settings(Settings::GoodAsHtml);
    let html = fleet.get("/h/studio-mac/config.json", &cookie).await;
    assert_eq!(html.status, StatusCode::OK);
    assert_eq!(html.header("content-type").unwrap(), "application/json");
    assert_eq!(html.json()["hostId"], "host-a");

    // Anything but a JSON object is a 502 with a sentence.
    for (settings, sentence) in [
        (Settings::Html, "not JSON"),
        (Settings::NotJson, "not JSON"),
        (Settings::NotAnObject, "not a JSON object"),
        (Settings::Oversized, "64 KiB"),
        (Settings::Redirect, "HTTP 302"),
    ] {
        page.answer_settings(settings);
        let answer = fleet.get("/h/studio-mac/config.json", &cookie).await;
        assert_eq!(answer.status, StatusCode::BAD_GATEWAY, "{settings:?}");
        assert!(
            answer.json()["error"].as_str().unwrap().contains(sentence),
            "{settings:?}: {}",
            answer.text()
        );
        assert_eq!(answer.header("content-type").unwrap(), "application/json");
        assert!(!answer.text().contains("<script"));
        only_hub_headers(&answer, &[]);
    }
}

#[tokio::test]
async fn makes_whatever_a_mac_offers_a_download() {
    let fleet = Fleet::start("downloads").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    // An HTML page the Mac wants shown inline is saved as bytes, never shown.
    let hostile = fleet
        .get(
            &format!("/h/studio-mac/downloads/{HOSTILE_DOWNLOAD}"),
            &cookie,
        )
        .await;
    assert_eq!(hostile.status, StatusCode::OK);
    assert!(
        hostile.text().contains("<script"),
        "the bytes are passed on"
    );
    assert_eq!(
        hostile.header("content-type").unwrap(),
        "application/octet-stream"
    );
    assert_eq!(
        hostile.header("content-disposition").unwrap(),
        "attachment; filename=\"steal.html\"; filename*=UTF-8''steal.html"
    );
    assert_eq!(
        hostile.header("content-security-policy").unwrap(),
        "sandbox; default-src 'none'"
    );
    assert_eq!(hostile.header("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(hostile.header("etag").unwrap(), "\"mac-tag\"");
    only_hub_headers(&hostile, &["content-disposition"]);
    assert_eq!(page.last().path, format!("/downloads/{HOSTILE_DOWNLOAD}"));

    // A movie keeps its kind, length and name.
    let movie = fleet
        .get(
            &format!("/h/studio-mac/downloads/{MOVIE_DOWNLOAD}"),
            &cookie,
        )
        .await;
    assert_eq!(movie.status, StatusCode::OK);
    assert_eq!(movie.body, MOVIE);
    assert_eq!(movie.header("content-type").unwrap(), "video/mp4");
    assert_eq!(
        movie.header("content-length").unwrap(),
        MOVIE.len().to_string()
    );
    assert_eq!(
        movie.header("content-disposition").unwrap(),
        "attachment; filename=\"Test iPhone _.mp4\"; filename*=UTF-8''Test%20iPhone%20%E2%9C%93.mp4"
    );
    assert!(movie.header("last-modified").is_some());
    only_hub_headers(&movie, &["content-disposition", "last-modified"]);

    // A reference the Mac does not know, or no longer does.
    let gone = fleet
        .get(
            "/h/studio-mac/downloads/CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
            &cookie,
        )
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert!(!gone.text().contains("<script"));
    only_hub_headers(&gone, &[]);

    // HEAD would use the reference up; it never reaches the Mac.
    let before = page.count();
    let head = fleet
        .send(
            "HEAD",
            &format!("/h/studio-mac/downloads/{MOVIE_DOWNLOAD}"),
            &[("cookie", &cookie)],
            Bytes::new(),
        )
        .await;
    assert_eq!(head.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(head.header("allow").unwrap(), "GET");
    assert_eq!(page.count(), before);
}

#[tokio::test]
async fn refuses_a_mac_that_answers_the_socket_with_a_page() {
    let fleet = Fleet::start("no-socket").await;
    let page = PageServer::start("host-a").await;
    page.socket_as_page
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    match fleet.socket("/h/studio-mac/ws", Some(&cookie), None).await {
        Err(WsError::Http(response)) => {
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            let body = String::from_utf8_lossy(response.body().as_deref().unwrap_or_default())
                .into_owned();
            assert!(body.contains("HTTP 200"), "{body}");
            assert!(!body.contains("<script"), "{body}");
            assert!(response.headers().get("set-cookie").is_none());
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(page.last().path, "/ws");
}

#[tokio::test]
async fn says_so_when_started_without_the_page() {
    let fleet = Fleet::start_without_page("no-page").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let listing = fleet.get("/api/fleet", &cookie).await;
    assert_eq!(listing.json()["page"], false);
    let before = page.count();
    let answer = fleet.get("/h/studio-mac/", &cookie).await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(answer.text().contains("--web-root"), "{}", answer.text());
    assert!(!answer.text().contains("<script"));
    assert!(
        answer
            .header("content-security-policy")
            .unwrap()
            .starts_with("default-src 'none'")
    );
    assert_eq!(
        fleet
            .get("/h/studio-mac/assets/index-AbC123.js", &cookie)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    // It never falls back to the Mac's page.
    assert_eq!(page.count(), before);

    // A folder given without a built page stops the hub from starting at all.
    let empty = scratch("empty-page");
    std::fs::create_dir_all(&empty).unwrap();
    let refused = tether_hub::Hub::start(tether_hub::HubConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        state_dir: scratch("empty-page-state"),
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: Some(empty.clone()),
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    })
    .await;
    match refused {
        Err(error) => assert!(error.to_string().contains("index.html"), "{error}"),
        Ok(_) => panic!("the hub started without a page in the folder it was given"),
    }
    let _ = std::fs::remove_dir_all(&empty);
}

#[tokio::test]
async fn carries_a_websocket_both_ways_with_large_messages() {
    let fleet = Fleet::start("socket").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&cookie), None)
        .await
        .unwrap();
    let seen = page.last();
    assert_eq!(seen.path, "/ws");
    assert_eq!(seen.headers["origin"], "http://localhost");
    assert!(!seen.headers.contains_key("cookie"));
    for (index, size) in [1usize, 1000, 64 * 1024, 1 << 20, (4 << 20) + 3]
        .into_iter()
        .enumerate()
    {
        let payload = pseudo_random(size, index as u64 + 1);
        socket
            .send(Message::Binary(payload.clone().into()))
            .await
            .unwrap();
        let echoed = socket.next().await.unwrap().unwrap();
        assert_eq!(
            echoed.into_data().as_ref(),
            payload.as_slice(),
            "{size} bytes"
        );
    }
    socket.send(Message::Text("hello".into())).await.unwrap();
    assert_eq!(
        socket.next().await.unwrap().unwrap(),
        Message::Text("hello".into())
    );
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn holds_back_a_mac_that_sends_faster_than_the_browser_reads() {
    let fleet = Fleet::start("slow").await;
    let page = PageServer::flooding("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&cookie), None)
        .await
        .unwrap();
    socket.next().await.unwrap().unwrap();
    // The browser stops reading. What the Mac managed to send stalls at what the sockets on the
    // way hold, instead of growing in the hub's or the connector's memory. How long the sockets
    // take to fill depends on how busy the machine is, so wait until two seconds add little.
    let sent = || page.flooded.load(std::sync::atomic::Ordering::Relaxed);
    let mut stalled = sent();
    let mut windows = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let later = sent();
        if later > 0 && later - stalled <= 1 << 20 {
            break;
        }
        windows += 1;
        assert!(windows < 10, "still sending: {stalled} then {later}");
        stalled = later;
    }
    println!(
        "slow reader: the Mac sent {:.1} MiB before stalling",
        stalled as f64 / (1 << 20) as f64
    );
    assert!(stalled < 64 << 20, "{stalled} bytes in flight");
    // A separate circuit on the very same link can answer while this one
    // is stalled. The reply must come from the Mac, not a hub-only endpoint.
    let neighbor = async || {
        let reply = tokio::time::timeout(
            Duration::from_secs(5),
            fleet.get("/h/studio-mac/config.json", &cookie),
        )
        .await
        .expect("a blocked reader held up the next circuit");
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.json()["hostId"], "host-a");
    };
    neighbor().await;

    // Read past the data already buffered. A successful local read alone
    // doesn't show that the sender made any more progress.
    // Require twice the allowed idle drift after probing the other circuit.
    let before_read = page.flooded.load(std::sync::atomic::Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(10), async {
        while page.flooded.load(std::sync::atomic::Ordering::Relaxed) - before_read < 2 << 20 {
            let frame = socket.next().await.unwrap().unwrap();
            assert_eq!(frame.len(), 64 * 1024);
        }
    })
    .await
    .expect("the Mac never resumed sending");

    // Stop reading again and drop the client without a close handshake.
    // A real TCP producer must be released even without draining its data.
    drop(socket);
    tokio::time::timeout(Duration::from_secs(5), page.flood_ended.notified())
        .await
        .expect("the disconnected browser left a Mac writer running");
    neighbor().await;
}

#[tokio::test]
async fn refuses_strangers_bad_tokens_and_what_was_removed() {
    let mut fleet = Fleet::start("refusals").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;

    // No cookie: no page, no socket, no pairing.
    assert_eq!(
        fleet
            .send("GET", "/h/studio-mac/config.json", &[], Bytes::new())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet
            .get("/h/studio-mac/config.json", "tether-hub=forged")
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    match fleet.socket("/h/studio-mac/ws", None, None).await {
        Err(WsError::Http(response)) => assert_eq!(response.status(), StatusCode::UNAUTHORIZED),
        other => panic!("{other:?}"),
    }
    let pairing = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("origin", &fleet.origin())],
            "{}",
        )
        .await;
    assert_eq!(pairing.status, StatusCode::UNAUTHORIZED);

    // A wrong invite.
    let wrong = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", &fleet.origin())],
            r#"{"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
        )
        .await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);

    // A bad token is refused, and the connector says why and waits long.
    let other_page = PageServer::start("host-b").await;
    let refused = tether_hub_link::Connector::start(
        tether_hub_link::ConnectorConfig::new(
            fleet.origin(),
            "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            other_page.address,
        ),
        StandIn::new("Other"),
    )
    .unwrap();
    match wait_for(&refused, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await
    {
        LinkStatus::Rejected { reason, retry_in } => {
            assert!(reason.contains("token"), "{reason}");
            assert!(retry_in >= Duration::from_secs(60));
        }
        _ => unreachable!(),
    }
    refused.stop().await;

    // Removing the invite ends the member's socket and session.
    let cookie = fleet.join().await;
    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&cookie), None)
        .await
        .unwrap();
    socket.send(Message::Text("before".into())).await.unwrap();
    assert_eq!(
        socket.next().await.unwrap().unwrap(),
        Message::Text("before".into())
    );
    tether_hub::admin::remove_invite(&fleet.state, "Test team").unwrap();
    let ended = tokio::time::timeout(WAIT, async {
        loop {
            match socket.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the socket ended");
    assert_eq!(
        fleet.get("/api/fleet", &cookie).await.status,
        StatusCode::UNAUTHORIZED
    );

    // Removing the Mac disconnects it, and its token stops working.
    tether_hub::admin::remove_host(&fleet.state, "studio-mac").unwrap();
    match wait_for(&connector, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await
    {
        LinkStatus::Rejected { reason, .. } => assert_eq!(
            reason,
            "This Mac was removed from the fleet. You can stop its link to the hub; to rejoin, it needs a new token from the hub."
        ),
        _ => unreachable!(),
    }
    connector.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn refuses_other_origins_and_host_names() {
    let fleet = Fleet::start("origins").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    let before = page.seen.lock().unwrap().len();

    for origin in ["https://evil.example.com", "http://localhost:1", "null"] {
        match fleet
            .socket("/h/studio-mac/ws", Some(&cookie), Some(origin))
            .await
        {
            Err(WsError::Http(response)) => {
                assert_eq!(response.status(), StatusCode::FORBIDDEN, "{origin}")
            }
            other => panic!("{origin}: {other:?}"),
        }
    }
    // Joining and pairing need the hub's own origin too.
    let join = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", "https://evil.example.com")],
            format!(r#"{{"secret":"{}"}}"#, fleet.invite),
        )
        .await;
    assert_eq!(join.status, StatusCode::FORBIDDEN);
    // The answer names the origin the hub takes and the one it was given.
    let said = join.json()["error"].as_str().unwrap().to_owned();
    assert!(said.contains(&fleet.origin()), "{said}");
    assert!(said.contains("“https://evil.example.com”"), "{said}");
    let pairing = fleet
        .send(
            "POST",
            "/api/hosts/studio-mac/pairing",
            &[("cookie", &cookie)],
            "{}",
        )
        .await;
    assert_eq!(pairing.status, StatusCode::FORBIDDEN);
    let said = pairing.json()["error"].as_str().unwrap().to_owned();
    assert!(said.contains("had no Origin header"), "{said}");
    assert!(said.contains("proxy"), "{said}");

    // A name the hub does not serve under (DNS rebinding) gets nothing.
    for host in ["evil.example.com", "evil.example.com:80", "192.0.2.4"] {
        let answer = fleet
            .send(
                "GET",
                "/h/studio-mac/config.json",
                &[("host", host), ("cookie", &cookie)],
                Bytes::new(),
            )
            .await;
        assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
        let answer = fleet
            .send("GET", "/", &[("host", host)], Bytes::new())
            .await;
        assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST, "{host}");
        // It says which host it received, which it answers to, and what to change.
        let said = answer.json()["error"].as_str().unwrap().to_owned();
        assert!(said.contains(&format!("not to “{host}”")), "{said}");
        assert!(
            said.contains("localhost, 127.0.0.1 and [::1] only"),
            "{said}"
        );
        assert!(said.contains("--public-origin"), "{said}");
    }
    // What a client sent reaches the answer bounded, and the answer stays JSON.
    let long = format!("{}.example.com", "a".repeat(400));
    let answer = fleet
        .send("GET", "/", &[("host", &long)], Bytes::new())
        .await;
    assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST);
    let said = answer.json()["error"].as_str().unwrap().to_owned();
    assert!(said.len() < 600, "{said}");
    assert!(!said.contains(&long), "{said}");
    // Any loopback name works, as for the Mac's own page.
    let local = fleet
        .send(
            "GET",
            "/h/studio-mac/config.json",
            &[
                ("host", &format!("localhost:{}", fleet.address.port())),
                ("cookie", &cookie),
            ],
            Bytes::new(),
        )
        .await;
    assert_eq!(local.status, StatusCode::OK);
    assert_eq!(page.seen.lock().unwrap().len(), before + 1);
}

// MARK: Circuits, with a hand-driven Mac

/// A Mac that speaks the link protocol by hand, to test what the connector never does.
struct HandMac {
    control: WebSocketStream<TcpStream>,
    token: String,
}

async fn dial(
    fleet: &Fleet,
    path: &str,
    token: &str,
) -> Result<WebSocketStream<TcpStream>, WsError> {
    let stream = TcpStream::connect(fleet.address).await.unwrap();
    let mut request = format!("ws://{}{path}", fleet.host())
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    client_async(request, stream)
        .await
        .map(|(socket, _)| socket)
}

#[tokio::test]
async fn a_second_connection_with_one_token_takes_the_place_of_the_first() {
    let fleet = Fleet::start("one-token").await;
    let token = fleet.add_mac("Studio Mac");
    let mut first = HandMac::connect(&fleet, &token).await;
    let mut second = HandMac::connect(&fleet, &token).await;
    let closed = loop {
        match tokio::time::timeout(WAIT, first.control.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Close(frame))) => break frame.expect("a close code"),
            Some(Ok(_)) => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(
        u16::from(closed.code),
        tether_hub_link::protocol::CLOSE_REPLACED
    );
    // The Mac shows the hub's reason as it is, and the guides quote it, wrapped anywhere.
    for guide in ["fleet-macs.md", "fleet-troubleshooting.md"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs");
        let text = std::fs::read_to_string(path.join(guide)).unwrap();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            text.contains(&format!("\"{}\"", closed.reason)),
            "docs/{guide} does not quote: {}",
            closed.reason
        );
    }
    // The newer connection stays the Mac's.
    second
        .control
        .send(Message::Ping(Vec::new().into()))
        .await
        .unwrap();
    loop {
        match tokio::time::timeout(WAIT, second.control.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Pong(_))) => break,
            Some(Ok(Message::Close(frame))) => panic!("the newer link was closed: {frame:?}"),
            Some(Ok(_)) => {}
            other => panic!("{other:?}"),
        }
    }
}

impl HandMac {
    async fn connect(fleet: &Fleet, token: &str) -> Self {
        let mut control = dial(fleet, CONTROL_PATH, token).await.unwrap();
        let hello = HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: "0.0.0".into(),
            features: Vec::new(),
        };
        control
            .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
            .await
            .unwrap();
        let mut mac = Self {
            control,
            token: token.to_owned(),
        };
        assert!(matches!(mac.next().await, HubMessage::Welcome { .. }));
        mac
    }

    async fn next(&mut self) -> HubMessage {
        loop {
            match tokio::time::timeout(WAIT, self.control.next())
                .await
                .unwrap()
            {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
                Some(Ok(_)) => {}
                other => panic!("{other:?}"),
            }
        }
    }

    async fn circuit_request(&mut self) -> String {
        match self.next().await {
            HubMessage::OpenCircuit { circuit } => circuit,
            other => panic!("{other:?}"),
        }
    }

    async fn claim(
        &self,
        fleet: &Fleet,
        circuit: &str,
    ) -> Result<WebSocketStream<TcpStream>, WsError> {
        dial(
            fleet,
            &format!("{CIRCUIT_PATH_PREFIX}{circuit}"),
            &self.token,
        )
        .await
    }
}

/// Answers the request on a claimed circuit with `body`, as JSON.
async fn answer(mut circuit: WebSocketStream<TcpStream>, body: &str) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        match circuit.next().await {
            Some(Ok(Message::Binary(bytes))) => request.extend_from_slice(&bytes),
            other => panic!("{other:?}"),
        }
    }
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    circuit
        .send(Message::Binary(reply.into_bytes().into()))
        .await
        .unwrap();
    circuit.send(Message::Binary(Bytes::new())).await.unwrap();
}

fn refused(result: Result<WebSocketStream<TcpStream>, WsError>) -> StatusCode {
    match result {
        Err(WsError::Http(response)) => response.status(),
        Ok(_) => panic!("the claim was accepted"),
        Err(other) => panic!("{other:?}"),
    }
}

/// Behind a reverse proxy every member and Mac comes from the proxy's address, so wrong secrets
/// from an address must never turn a right one from it away.
#[tokio::test]
async fn lets_a_right_secret_in_after_many_wrong_ones() {
    let mut fleet = Fleet::start("wrong-secrets").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    for _ in 0..40 {
        let wrong = fleet
            .send(
                "POST",
                "/api/join",
                &[("origin", &fleet.origin())],
                r#"{"secret":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}"#,
            )
            .await;
        assert_eq!(wrong.status, StatusCode::FORBIDDEN);
        let wrong = dial(
            &fleet,
            CONTROL_PATH,
            "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        )
        .await;
        assert_eq!(refused(wrong), StatusCode::UNAUTHORIZED);
    }

    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;
    let answer = fleet.get("/h/studio-mac/config.json", &cookie).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    connector.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn only_shared_session_hosts_can_negotiate_member_confirmations() {
    use tether_hub_link::protocol::{
        ConfirmedSession, FEATURE_AGENTS_ONLY as dedicated, FEATURE_CONFIRM_SESSIONS as confirm,
        FEATURE_SESSIONS as sessions, FEATURE_SINGLE_USE as single,
    };
    let mut fleet = Fleet::start("confirmation").await;
    let token = fleet.add_mac("Mac A");
    for (features, expected) in [
        (vec![confirm], false),
        (vec![sessions], false),
        (vec![sessions, confirm, dedicated], false),
        (vec![sessions, confirm, single], false),
        (vec![sessions, confirm], true),
    ] {
        let mut mac = HandMac {
            control: dial(&fleet, CONTROL_PATH, &token).await.unwrap(),
            token: token.clone(),
        };
        let hello = HostMessage::Hello {
            protocol: PROTOCOL_VERSION,
            tether_version: "test".into(),
            features: features.into_iter().map(str::to_owned).collect(),
        };
        mac.control
            .send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
        let HubMessage::Welcome { features, .. } = mac.next().await else {
            panic!("missing welcome")
        };
        assert_eq!(features.iter().any(|name| name == confirm), expected);
        if !expected {
            continue;
        }
        let HubMessage::Members { members, .. } = mac.next().await else {
            panic!("missing roster")
        };
        let owner = members.first().unwrap();
        let row = serde_json::json!({"id":"phone","name":"Phone","kind":"simulator","platform":"iOS","state":"booted",
            "session":{"holder":"member","member":{"id":owner,"name":"QA"},"state":"held","since":0,"id":"hold"}});
        for (devices, grants) in [
            (
                vec![row],
                vec![ConfirmedSession {
                    device: "phone".into(),
                    member: owner.clone(),
                    session: "hold".into(),
                }],
            ),
            (vec![], vec![]),
        ] {
            let report = serde_json::json!({"type":"devices","devices":devices});
            mac.control
                .send(Message::text(report.to_string()))
                .await
                .unwrap();
            assert_eq!(
                mac.next().await,
                HubMessage::ConfirmedSessions { sessions: grants }
            );
        }
    }
    fleet.stop().await;
}

#[tokio::test]
async fn takes_each_circuit_once_and_only_from_its_own_mac() {
    let fleet = Fleet::start("circuits").await;
    let token_a = fleet.add_mac("Mac A");
    let token_b = fleet.add_mac("Mac B");
    let mut mac_a = HandMac::connect(&fleet, &token_a).await;
    let mac_b = HandMac::connect(&fleet, &token_b).await;
    let cookie = fleet.join().await;

    let request = tokio::spawn({
        let address = fleet.address;
        let cookie = cookie.clone();
        async move {
            support::Fleet::view(address)
                .get("/h/mac-a/config.json", &cookie)
                .await
        }
    });
    let circuit = mac_a.circuit_request().await;
    assert!(
        circuit.len() >= 43,
        "circuit ids are unguessable: {circuit}"
    );
    // Mac B's token cannot take Mac A's circuit, and trying does not spend it.
    assert_eq!(
        refused(mac_b.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
    // Neither can a made-up one.
    assert_eq!(
        refused(mac_a.claim(&fleet, "made-up").await),
        StatusCode::NOT_FOUND
    );
    let claimed = mac_a.claim(&fleet, &circuit).await.unwrap();
    // Once taken it is gone.
    assert_eq!(
        refused(mac_a.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
    answer(claimed, r#"{"from":"A"}"#).await;
    let response = request.await.unwrap();
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.json()["from"], "A");
}

#[tokio::test]
async fn forgets_a_circuit_nobody_claimed_in_time() {
    let fleet = Fleet::start("expiry").await;
    let token = fleet.add_mac("Mac A");
    let mut mac = HandMac::connect(&fleet, &token).await;
    let cookie = fleet.join().await;
    let started = Instant::now();
    let request = tokio::spawn({
        let address = fleet.address;
        let cookie = cookie.clone();
        async move {
            support::Fleet::view(address)
                .get("/h/mac-a/config.json", &cookie)
                .await
        }
    });
    let circuit = mac.circuit_request().await;
    let response = request.await.unwrap();
    assert_eq!(response.status, StatusCode::GATEWAY_TIMEOUT);
    assert!(started.elapsed() >= Duration::from_secs(9));
    assert_eq!(
        refused(mac.claim(&fleet, &circuit).await),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn gives_a_slow_mac_as_long_as_host_reply_wait_says_without_a_restart() {
    use tether_hub::command::{Command, Settings, run};
    let fleet = Fleet::start("reply-wait").await;
    let token = fleet.add_mac("Mac A");
    let mut mac = HandMac::connect(&fleet, &token).await;
    let cookie = fleet.join().await;
    // The running hub follows the file: five seconds instead of the thirty it started with.
    let partial = fleet.state_dir.join("settings.json.new");
    std::fs::write(
        &partial,
        r#"{"version":1,"settings":{"host-reply-wait":"5s"}}"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, fleet.state_dir.join("settings.json")).unwrap();
    let settings = Settings::for_folder(fleet.state_dir.clone());
    eventually("the hub follows its settings", async || {
        let mut out = Vec::new();
        let status = Command::Status { json: true };
        run(&status, &settings, "tether-hub", &mut out)
            .await
            .unwrap();
        let live: serde_json::Value = serde_json::from_slice(&out).unwrap();
        live["hub"]["settings"]["host-reply-wait"] == "5s"
    })
    .await;

    let started = Instant::now();
    let request = tokio::spawn({
        let address = fleet.address;
        let cookie = cookie.clone();
        async move {
            support::Fleet::view(address)
                .get("/h/mac-a/config.json", &cookie)
                .await
        }
    });
    let circuit = mac.circuit_request().await;
    // The Mac takes the request and never answers it.
    let _claimed = mac.claim(&fleet, &circuit).await.unwrap();
    let response = request.await.unwrap();
    assert_eq!(response.status, StatusCode::GATEWAY_TIMEOUT);
    assert!(
        response.text().contains("did not answer in time"),
        "{}",
        response.text()
    );
    let waited = started.elapsed();
    assert!(
        (Duration::from_secs(4)..Duration::from_secs(25)).contains(&waited),
        "{waited:?}"
    );
}

#[tokio::test]
async fn keeps_two_macs_apart() {
    let fleet = Fleet::start("two").await;
    let page_a = PageServer::start("host-a").await;
    let page_b = PageServer::start("host-b").await;
    let token_a = fleet.add_mac("Mac A");
    let token_b = fleet.add_mac("Mac B");
    let actions_a = StandIn::new("iPhone A");
    let actions_b = StandIn::new("iPhone B");
    let _a = fleet.connect(&token_a, &page_a, actions_a.clone()).await;
    let _b = fleet.connect(&token_b, &page_b, actions_b.clone()).await;
    let cookie = fleet.join().await;

    for _ in 0..3 {
        assert_eq!(
            fleet.get("/h/mac-a/config.json", &cookie).await.json()["hostId"],
            "host-a"
        );
        assert_eq!(
            fleet.get("/h/mac-b/config.json", &cookie).await.json()["hostId"],
            "host-b"
        );
    }
    let mut socket_a = fleet
        .socket("/h/mac-a/ws", Some(&cookie), None)
        .await
        .unwrap();
    let mut socket_b = fleet
        .socket("/h/mac-b/ws", Some(&cookie), None)
        .await
        .unwrap();
    socket_a.send(Message::Text("a".into())).await.unwrap();
    socket_b.send(Message::Text("b".into())).await.unwrap();
    assert_eq!(
        socket_a.next().await.unwrap().unwrap(),
        Message::Text("a".into())
    );
    assert_eq!(
        socket_b.next().await.unwrap().unwrap(),
        Message::Text("b".into())
    );
    assert!(
        page_a
            .seen
            .lock()
            .unwrap()
            .iter()
            .all(|seen| seen.path != "/ws" || seen.headers["origin"] == "http://localhost")
    );
    assert_eq!(page_a.seen.lock().unwrap().len(), 4);
    assert_eq!(page_b.seen.lock().unwrap().len(), 4);

    // Pairing asks the right Mac.
    let code = fleet
        .send(
            "POST",
            "/api/hosts/mac-b/pairing",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            r#"{"browser":"Chrome on Mac"}"#,
        )
        .await;
    assert_eq!(code.status, StatusCode::OK, "{}", code.text());
    assert_eq!(code.json()["code"], "123456");
    assert!(actions_a.requesters.lock().unwrap().is_empty());
    assert_eq!(
        *actions_b.requesters.lock().unwrap(),
        ["Test team (Chrome on Mac)"]
    );

    // A Mac that is not connected answers nothing, and one not in the fleet has no address.
    fleet.add_mac("Mac D");
    assert_eq!(
        fleet.get("/h/mac-d/config.json", &cookie).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        fleet.get("/h/mac-c/config.json", &cookie).await.status,
        StatusCode::NOT_FOUND
    );
    let unknown = fleet
        .send(
            "POST",
            "/api/hosts/mac-c/pairing",
            &[("cookie", &cookie), ("origin", &fleet.origin())],
            "{}",
        )
        .await;
    assert_eq!(unknown.status, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn reconnects_after_the_hub_restarts() {
    let mut fleet = Fleet::start("restart").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    fleet.restart().await;
    wait_for(&connector, |status| {
        matches!(
            status,
            LinkStatus::Disconnected { .. } | LinkStatus::Connecting
        )
    })
    .await;
    wait_for(&connector, |status| {
        matches!(status, LinkStatus::Connected { .. })
    })
    .await;
    // The session outlived the restart too.
    let answer = fleet.get("/h/studio-mac/config.json", &cookie).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.json()["hostId"], "host-a");
    connector.stop().await;
    fleet.stop().await;
}

// MARK: Load

fn device(id: u32, name: &str, kind: &str, state: &str) -> tether_hub_link::DeviceSummary {
    tether_hub_link::DeviceSummary {
        id: format!("00000000-0000-0000-0000-{id:012}"),
        name: name.into(),
        kind: kind.into(),
        platform: "iOS".into(),
        os_version: Some("26.0".into()),
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: state.into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    }
}

/// A Mac with a simulator running, one shut down, a real iPhone and an emulator starting.
fn busy_mac() -> std::sync::Arc<StandIn> {
    std::sync::Arc::new(StandIn {
        runtimes: None,
        devices: vec![
            device(1, "Test iPhone", "simulator", "booted"),
            device(2, "Test iPad", "simulator", "shutdown"),
            device(3, "Real iPhone", "physical", "booted"),
            device(4, "Test Pixel", "emulator", "booting"),
        ],
        code: "123456".into(),
        requesters: std::sync::Mutex::new(Vec::new()),
        members: std::sync::Mutex::new(Vec::new()),
    })
}

#[tokio::test]
async fn shows_each_macs_load_and_keeps_it_across_a_restart() {
    let mut fleet = Fleet::start("load").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    fleet.add_mac("Spare Mac");
    let connector = fleet
        .connect_reporting(&token, &page, busy_mac(), Some(SteadyLoad::new(72, 61)))
        .await;
    let cookie = fleet.join().await;

    let mut hosts = serde_json::Value::Null;
    eventually("the load is reported", async || {
        hosts = fleet.get("/api/fleet", &cookie).await.json()["hosts"].clone();
        hosts[0]["load"].is_object() && hosts[0]["total"] == 4
    })
    .await;
    let studio = &hosts[0];
    assert_eq!(studio["load"]["cpu"], 72.0);
    assert_eq!(studio["load"]["memory"], 61.0);
    assert_eq!(studio["load"]["memory_total_bytes"], 32u64 << 30);
    assert_eq!(studio["load"]["starting_device"], true);
    assert_eq!(studio["load"]["stale"], false);
    assert!(studio["load"]["reported_at"].as_i64().unwrap() > 0);
    assert_eq!(studio["level"], "busy");
    // The shut-down simulator and the real iPhone.
    assert_eq!(studio["free"], 2);
    assert!(studio["last_seen"].is_i64());
    let spare = &hosts[1];
    assert_eq!(spare["connected"], false);
    assert_eq!(spare["load"], serde_json::Value::Null);
    assert_eq!(spare["level"], "unknown");
    assert_eq!((&spare["free"], &spare["total"]), (&0.into(), &0.into()));
    assert_eq!(spare["last_seen"], serde_json::Value::Null);

    // Only members see the history, over the ranges the page offers.
    let anonymous = fleet.get("/api/resources", "").await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let wrong = fleet.get("/api/resources?range=2d", &cookie).await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    let day = fleet.get("/api/resources", &cookie).await.json();
    assert_eq!((&day["range"], &day["step"]), (&"24h".into(), &600.into()));
    assert_eq!(
        day["to"].as_i64().unwrap() - day["from"].as_i64().unwrap(),
        86_400
    );
    // A Mac that is connected is listed before its first minute is over; one that never
    // reported is not.
    assert_eq!(day["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(day["hosts"][0]["id"], "studio-mac");

    // Stopping writes the minute in progress; the restarted hub has it.
    fleet.restart().await;
    wait_for(&connector, |status| {
        matches!(status, LinkStatus::Connected { .. })
    })
    .await;
    let hour = fleet.get("/api/resources?range=1h", &cookie).await.json();
    assert_eq!(hour["step"], 60);
    let samples = hour["hosts"][0]["samples"].as_array().unwrap().clone();
    assert!(!samples.is_empty(), "{hour}");
    let last = samples.last().unwrap();
    assert_eq!(
        (&last["cpu"], &last["memory"]),
        (&72.0.into(), &61.0.into())
    );
    assert_eq!(
        (&last["free"], &last["devices"], &last["starting"]),
        (&2.into(), &4.into(), &true.into())
    );
    let t = last["t"].as_i64().unwrap();
    assert!(t >= hour["from"].as_i64().unwrap() && t < hour["to"].as_i64().unwrap());
    assert!(std::fs::metadata(fleet.state_dir.join("hub.sqlite3")).is_ok());

    // When the Mac goes, its card has no load, and says when it was last seen.
    connector.stop().await;
    eventually("the Mac is shown as gone", async || {
        let hosts = fleet.get("/api/fleet", &cookie).await.json()["hosts"].clone();
        hosts[0]["connected"] == false
            && hosts[0]["load"].is_null()
            && hosts[0]["level"] == "unknown"
            && hosts[0]["last_seen"].is_i64()
    })
    .await;
    fleet.stop().await;
}

#[tokio::test]
async fn lists_a_mac_from_before_load_reports_and_tolerates_newer_messages() {
    let fleet = Fleet::start("old-mac").await;
    let token = fleet.add_mac("Studio Mac");
    let cookie = fleet.join().await;

    // A Mac from before load reports: hello, then its devices, and never a load report. It
    // ignores the features the welcome lists.
    let mut control = dial(&fleet, CONTROL_PATH, &token).await.unwrap();
    let send = async |control: &mut WebSocketStream<TcpStream>, value: serde_json::Value| {
        control
            .send(Message::Text(value.to_string().into()))
            .await
            .unwrap();
    };
    send(
        &mut control,
        serde_json::json!({"type": "hello", "protocol": PROTOCOL_VERSION, "tether_version": "0.3.0"}),
    )
    .await;
    let welcome = loop {
        match tokio::time::timeout(WAIT, control.next()).await.unwrap() {
            Some(Ok(Message::Text(text))) => {
                break serde_json::from_str::<serde_json::Value>(&text).unwrap();
            }
            Some(Ok(_)) => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(welcome["type"], "welcome");
    assert_eq!(
        welcome["features"],
        serde_json::json!(["load", "sessions", "admission"])
    );
    let devices = |state: &str| {
        serde_json::json!({"type": "devices", "devices": [
            {"id": "00000000-0000-0000-0000-00000000A001", "name": "Test iPhone", "kind": "simulator",
             "platform": "iOS", "state": state}
        ]})
    };
    send(&mut control, devices("booted")).await;
    let listed = async |state: &str| {
        let hosts = fleet.get("/api/fleet", &cookie).await.json()["hosts"].clone();
        hosts[0]["connected"] == true && hosts[0]["devices"][0]["state"] == state
    };
    eventually("the devices are listed", async || listed("booted").await).await;
    let host = fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
    assert_eq!(host["load"], serde_json::Value::Null);
    assert_eq!(host["level"], "unknown");
    assert_eq!((&host["free"], &host["total"]), (&0.into(), &1.into()));

    // A legacy reporter need not implement the new inventory checks. A
    // different spelling of the same ID hides both rows on the hub, even
    // when the duplicate is a USB device. A clean report can recover.
    let mut ambiguous = devices("booted");
    let mut alias = ambiguous["devices"][0].clone();
    alias["id"] = alias["id"].as_str().unwrap().to_lowercase().into();
    alias["kind"] = "physical".into();
    ambiguous["devices"].as_array_mut().unwrap().push(alias);
    send(&mut control, ambiguous).await;
    eventually("neither conflicting target is advertised", async || {
        let host = fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
        host["connected"] == true
            && host["total"] == 0
            && host["devices"].as_array().is_some_and(Vec::is_empty)
    })
    .await;

    // A message from a later version, which this hub does not know, leaves the link up.
    send(
        &mut control,
        serde_json::json!({"type": "sessions", "sessions": [{"device": "x"}]}),
    )
    .await;
    send(&mut control, devices("shutdown")).await;
    eventually("the link stayed up", async || listed("shutdown").await).await;

    // A load report out of range is read as the most it can be.
    send(
        &mut control,
        serde_json::json!({"type": "load", "cpu_percent": 250.0, "memory_percent": -3.0,
                           "memory_total_bytes": 17_179_869_184u64, "starting_device": false}),
    )
    .await;
    eventually("the load is listed", async || {
        let host = fleet.get("/api/fleet", &cookie).await.json()["hosts"][0].clone();
        host["load"]["cpu"] == 100.0
            && host["load"]["memory"] == 0.0
            && host["level"] == "overloaded"
    })
    .await;
}

#[tokio::test]
async fn local_hub_logs_are_bounded_read_only_and_outlive_the_hub() {
    let mut fleet = Fleet::start("local-log").await;
    let page = PageServer::start("log-worker").await;
    let token = fleet.add_mac("Private Worker Label");
    let connector = fleet
        .connect_reporting(&token, &page, busy_mac(), None)
        .await;
    let directory = fleet.state_dir.clone();
    let run = async |args: &[&str]| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"));
        child
            .env_clear()
            .arg("--state-dir")
            .arg(&directory)
            .args(args);
        tokio::task::spawn_blocking(move || child.output().unwrap())
            .await
            .unwrap()
    };
    // The hub saves its events once a second, and the command reads what is saved.
    let mut page = serde_json::Value::Null;
    eventually("the connection is in the saved history", async || {
        let result = run(&["logs", "--json", "--lines", "1"]).await;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let body = String::from_utf8(result.stdout).unwrap();
        assert!(
            !body.contains(&token) && !body.contains("127.0.0.1"),
            "{body}"
        );
        page = serde_json::from_str(&body).unwrap();
        page["entries"][0]["event"] == "worker.connected"
    })
    .await;
    let last = page["entries"].as_array().unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0]["label"], "Private Worker Label");
    let cursor = page["cursor"].as_str().unwrap();
    for path in ["/v1/logs", "/api/v1/logs"] {
        assert_eq!(fleet.get(path, "").await.status, StatusCode::NOT_FOUND);
    }
    let ask = async || {
        let answer = run(&["events", "--json", "--after", cursor]).await;
        assert!(answer.status.success());
        serde_json::from_slice::<serde_json::Value>(&answer.stdout).unwrap()
    };
    assert_eq!(ask().await["entries"], serde_json::json!([]));
    connector.stop().await;
    eventually("disconnect follows cursor exactly once", async || {
        ask().await["entries"][0]["event"] == "worker.disconnected"
    })
    .await;
    let next = ask().await;
    assert_eq!(next["entries"].as_array().unwrap().len(), 1);
    assert_ne!(next["cursor"], cursor);
    assert!(run(&["logs", "--lines=2"]).await.status.success());
    assert_eq!(run(&["logs", "--lines=0"]).await.status.code(), Some(2));
    assert_eq!(
        run(&["logs", "--lines", "513"]).await.status.code(),
        Some(2)
    );
    assert_eq!(run(&["status", "--lines=1"]).await.status.code(), Some(2));
    assert_eq!(
        run(&["events", "--since", "yesterday"]).await.status.code(),
        Some(2)
    );
    assert_eq!(
        run(&["logs", "--after", "invalid"]).await.status.code(),
        Some(2)
    );
    fleet.restart().await;
    // The cursor still works after a restart, and with no hub running.
    let events = |page: serde_json::Value| -> Vec<String> {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["event"].as_str().unwrap().to_owned())
            .collect()
    };
    eventually("the restart follows the cursor", async || {
        let after = events(ask().await);
        after[0] == "worker.disconnected"
            && after.contains(&"hub.stopping".to_owned())
            && after.last().is_some_and(|event| event != "hub.stopping")
    })
    .await;
    fleet.stop().await;
    assert_eq!(events(ask().await).last().unwrap(), "hub.stopping");
    assert!(!directory.join("hub.sock").exists());
}

#[tokio::test]
async fn answers_status_over_its_socket_and_the_folder_when_stopped() {
    use tether_hub::command::{Command, Settings, run};
    let mut fleet = Fleet::start("status").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    fleet.add_mac("Spare Mac");
    let connector = fleet
        .connect_reporting(&token, &page, busy_mac(), Some(SteadyLoad::new(20, 30)))
        .await;
    let settings = Settings::for_folder(fleet.state_dir.clone());
    let socket = fleet.state_dir.join("hub.sock");
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let metadata = std::fs::metadata(&socket).unwrap();
    assert!(metadata.file_type().is_socket());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);

    let status = async |json: bool| {
        let mut out = Vec::new();
        run(&Command::Status { json }, &settings, "tether-hub", &mut out)
            .await
            .unwrap();
        String::from_utf8(out).unwrap()
    };
    let mut live = serde_json::Value::Null;
    eventually("status shows the load", async || {
        live = serde_json::from_str(&status(true).await).unwrap();
        live["hosts"][0]["load"].is_object()
    })
    .await;
    assert_eq!(live["hub"]["running"], true);
    assert_eq!(live["hub"]["listen"], fleet.host());
    assert_eq!(live["hosts"][0]["level"], "calm");
    assert_eq!(live["hosts"][0]["devices"].as_array().unwrap().len(), 4);
    assert_eq!(live["hosts"][1]["connected"], false);
    let table = status(false).await;
    assert!(
        table.starts_with(&format!("The hub is running on {}", fleet.host())),
        "{table}"
    );
    assert!(
        table.contains("studio-mac  Studio Mac  yes        calm"),
        "{table}"
    );
    assert!(
        table.contains("  Test iPad    iOS 26.0  simulator  shutdown"),
        "{table}"
    );

    // The hub's HTTP address has no status, whatever a page sends.
    let over_http = fleet.get("/v1/status", "").await;
    assert_eq!(over_http.status, StatusCode::NOT_FOUND);
    let over_http = fleet.get("/api/status", "").await;
    assert_eq!(over_http.status, StatusCode::NOT_FOUND);

    // A second hub with the same folder is refused while the first runs.
    let second = tether_hub::Hub::start(tether_hub::HubConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        state_dir: fleet.state_dir.clone(),
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: None,
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    })
    .await;
    let error = second.err().expect("a second hub is refused").to_string();
    assert!(error.contains("Another hub is running"), "{error}");

    connector.stop().await;
    fleet.stop().await;
    assert!(!socket.exists());
    let offline: serde_json::Value = serde_json::from_str(&status(true).await).unwrap();
    assert_eq!(offline["hub"]["running"], false);
    assert_eq!(offline["hosts"][0]["id"], "studio-mac");
    assert!(offline["hosts"][0]["last_seen"].is_i64());
    assert_eq!(offline["hosts"][0]["last_sample"]["cpu"], 20.0);
    assert!(offline["hosts"][1]["last_sample"].is_null());
    let table = status(false).await;
    assert!(
        table.starts_with("No hub is running with the state folder"),
        "{table}"
    );
    assert!(
        table.contains("studio-mac  Studio Mac  no         -     20%"),
        "{table}"
    );

    // A socket left behind by a hub that ended without cleaning up is no hub.
    std::os::unix::net::UnixListener::bind(&socket)
        .map(drop)
        .unwrap();
    assert!(status(false).await.starts_with("No hub is running"));
    fleet.restart().await;
    assert!(status(false).await.starts_with("The hub is running"));
    fleet.stop().await;

    let missing = run(
        &Command::Status { json: false },
        &Settings::for_folder(scratch("status-none")),
        "tether-hub",
        &mut Vec::new(),
    )
    .await
    .unwrap_err();
    assert!(
        missing.contains("no hub has run with that folder"),
        "{missing}"
    );
}

// MARK: Measurements, reported rather than checked

fn median(values: &mut [Duration]) -> Duration {
    values.sort();
    values[values.len() / 2]
}

async fn direct_socket(page: &PageServer) -> WebSocketStream<TcpStream> {
    let stream = TcpStream::connect(page.address).await.unwrap();
    stream.set_nodelay(true).unwrap();
    let mut request = "ws://localhost/ws".into_client_request().unwrap();
    request
        .headers_mut()
        .insert("origin", "http://localhost".parse().unwrap());
    tokio_tungstenite::client_async_with_config(request, stream, Some(page_socket_config()))
        .await
        .unwrap()
        .0
}

async fn throughput(socket: WebSocketStream<TcpStream>) -> f64 {
    const MESSAGE: usize = 256 * 1024;
    const COUNT: usize = 256;
    let (mut sink, mut stream) = socket.split();
    let payload = Bytes::from(pseudo_random(MESSAGE, 9));
    let started = Instant::now();
    let writer = tokio::spawn(async move {
        for _ in 0..COUNT {
            sink.send(Message::Binary(payload.clone())).await.unwrap();
        }
        sink
    });
    let mut received = 0;
    while received < MESSAGE * COUNT {
        received += stream.next().await.unwrap().unwrap().into_data().len();
    }
    let elapsed = started.elapsed();
    drop(writer.await.unwrap());
    // Bytes carried each way per second.
    (MESSAGE * COUNT) as f64 / elapsed.as_secs_f64() / (1 << 20) as f64
}

async fn round_trips(socket: &mut WebSocketStream<TcpStream>) -> Duration {
    let mut times = Vec::new();
    for _ in 0..300 {
        let started = Instant::now();
        socket
            .send(Message::Binary(Bytes::from_static(&[1; 32])))
            .await
            .unwrap();
        socket.next().await.unwrap().unwrap();
        times.push(started.elapsed());
    }
    median(&mut times[50..].to_vec())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measures_a_circuit_on_loopback() {
    let fleet = Fleet::start("measure").await;
    let page = PageServer::start("host-a").await;
    let token = fleet.add_mac("Studio Mac");
    let _connector = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let cookie = fleet.join().await;

    let direct = throughput(direct_socket(&page).await).await;
    let hub = throughput(
        fleet
            .socket("/h/studio-mac/ws", Some(&cookie), None)
            .await
            .unwrap(),
    )
    .await;
    let direct_trip = round_trips(&mut direct_socket(&page).await).await;
    let hub_trip = round_trips(
        &mut fleet
            .socket("/h/studio-mac/ws", Some(&cookie), None)
            .await
            .unwrap(),
    )
    .await;
    let started = Instant::now();
    fleet.get("/h/studio-mac/config.json", &cookie).await;
    let request = started.elapsed();
    println!(
        "loopback, debug build: echo throughput {direct:.0} MiB/s direct, {hub:.0} MiB/s through the hub; \
         median round trip {direct_trip:?} direct, {hub_trip:?} through the hub (+{:?}); \
         one page request through a new circuit {request:?}",
        hub_trip.saturating_sub(direct_trip)
    );
}

#[tokio::test]
async fn answers_the_health_check_a_container_runs() {
    let mut fleet = Fleet::start("health").await;
    let response = fleet.get("/healthz", "").await;
    assert_eq!(response.header("x-tether-hub").as_deref(), Some("ok"));
    assert_eq!(response.text(), "ok\n");
    let settings = tether_hub::command::Settings::default().with_option("listen", fleet.host());
    tether_hub::command::health(&settings).await.unwrap();
    // A hub on every address is checked over loopback.
    let everywhere = tether_hub::command::Settings::default()
        .with_option("listen", format!("0.0.0.0:{}", fleet.address.port()));
    tether_hub::command::health(&everywhere).await.unwrap();
    fleet.stop().await;
    let error = tether_hub::command::health(&settings).await.unwrap_err();
    assert!(error.starts_with("No hub answers on 127.0.0.1:"), "{error}");
}

#[tokio::test]
async fn counts_an_upgraded_socket_against_the_connection_limit() {
    let mut fleet = Fleet::start_with_connection_limit("limit", 1).await;
    let token = fleet.add_mac("Studio Mac");
    let mac = HandMac::connect(&fleet, &token).await;
    let settings = tether_hub::command::Settings::default().with_option("listen", fleet.host());
    // The Mac's link, upgraded from a request, still holds the one place: nothing else is served.
    assert!(tether_hub::command::health(&settings).await.is_err());
    // Its place is free once it closes.
    drop(mac);
    let deadline = tokio::time::Instant::now() + WAIT;
    while tether_hub::command::health(&settings).await.is_err() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the closed link's place was not freed"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    fleet.stop().await;
}

#[tokio::test]
async fn commands_name_the_state_folder_they_cannot_use_and_status_reads_a_read_only_one() {
    use std::os::unix::fs::PermissionsExt;
    use tether_hub::command::{Command, Settings, run};
    let folder = scratch("read-only-state");
    let settings = Settings::for_folder(folder.clone());
    let config = tether_hub::HubConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        state_dir: folder.clone(),
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: None,
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    };
    run(
        &Command::HostAdd("Build Mac".into()),
        &settings,
        "tether-hub",
        &mut Vec::new(),
    )
    .await
    .unwrap();
    // A hub that ran and stopped leaves its database behind.
    tether_hub::Hub::start(config.clone())
        .await
        .unwrap()
        .shutdown()
        .await;

    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let added = run(
        &Command::HostAdd("Test Mac".into()),
        &settings,
        "tether-hub",
        &mut Vec::new(),
    )
    .await;
    let mut out = Vec::new();
    let status = run(
        &Command::Status { json: false },
        &settings,
        "tether-hub",
        &mut out,
    )
    .await;
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let error = added.unwrap_err();
    assert!(
        error.starts_with(&format!(
            "Could not write hub.json in the state folder {}: ",
            folder.display()
        )),
        "{error}"
    );
    assert!(error.contains("The hub needs to write there"), "{error}");
    status.unwrap();
    assert!(String::from_utf8(out).unwrap().contains("build-mac"));

    // A database from a newer hub: serve and status say the same.
    let database = folder.join("hub.sqlite3");
    rusqlite::Connection::open(&database)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    let serving = tether_hub::Hub::start(config)
        .await
        .err()
        .unwrap()
        .to_string();
    let reading = run(
        &Command::Status { json: false },
        &settings,
        "tether-hub",
        &mut Vec::new(),
    )
    .await
    .unwrap_err();
    assert_eq!(serving, reading);
    assert!(
        serving.contains(&database.display().to_string()),
        "{serving}"
    );
    assert!(serving.contains("newer version of the hub"), "{serving}");
    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn runs_the_same_commands_under_either_program_name() {
    use tether_hub::command::{Command, Settings, run};
    let folder = scratch("commands");
    let settings = Settings::for_folder(folder.clone());
    let mut out = Vec::new();
    run(&Command::HostList, &settings, "tether hub", &mut out)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "No Macs. Add one with: tether hub host add <name>\n"
    );
    let mut out = Vec::new();
    run(
        &Command::HostAdd("Build Mac".into()),
        &settings,
        "tether-hub",
        &mut out,
    )
    .await
    .unwrap();
    let printed = String::from_utf8(out).unwrap();
    assert!(printed.starts_with("Added the Mac “Build Mac” as build-mac."));
    assert!(printed.contains("tether serve --hub http://localhost:48640 --hub-token-file <file>"));
    let mut out = Vec::new();
    run(&Command::HostList, &settings, "tether-hub", &mut out)
        .await
        .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "build-mac\tBuild Mac\n");
    let error = run(
        &Command::HostAdd("Build Mac".into()),
        &settings,
        "tether-hub",
        &mut Vec::new(),
    )
    .await
    .unwrap_err();
    assert!(error.contains("is taken"), "{error}");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn keeps_one_host_and_one_token_for_the_mac_the_hub_runs_on() {
    use std::os::unix::fs::PermissionsExt;
    use tether_hub::admin::{self, LOCAL_HOST_TOKEN_FILE};
    use tether_hub::store::StateDir;

    let folder = scratch("local-host");
    let state = StateDir::open(&folder).unwrap();
    // Another Mac already has the name.
    admin::add_host(&state, "Test Mac").unwrap();

    let first = admin::local_host(&state, "Test Mac").unwrap();
    assert!(first.added);
    assert_eq!(first.record.name, "Test Mac 2");
    assert_eq!(first.token_file, folder.join(LOCAL_HOST_TOKEN_FILE));
    let metadata = std::fs::metadata(&first.token_file).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    let token = std::fs::read_to_string(&first.token_file).unwrap();
    assert!(tether_hub::secrets::matches(
        &first.record.token_hash,
        token.trim()
    ));

    // The next run finds the same host and keeps the token, even if someone opened the file up.
    std::fs::set_permissions(&first.token_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let again = admin::local_host(&state, "Test Mac").unwrap();
    assert!(!again.added);
    assert_eq!(again.record.id, first.record.id);
    assert_eq!(std::fs::read_to_string(&again.token_file).unwrap(), token);
    let metadata = std::fs::metadata(&again.token_file).unwrap();
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    assert_eq!(admin::fleet(&state).unwrap().hosts.len(), 2);

    // Removed from the hub, it is added again with a new token.
    admin::remove_host(&state, &first.record.id).unwrap();
    let readded = admin::local_host(&state, "Test Mac").unwrap();
    assert!(readded.added);
    assert_ne!(std::fs::read_to_string(&readded.token_file).unwrap(), token);
    assert_eq!(admin::fleet(&state).unwrap().hosts.len(), 2);
    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn a_hub_that_cannot_start_says_which_folder_or_address_is_the_problem() {
    use std::os::unix::fs::PermissionsExt;
    let config = |listen, state_dir| tether_hub::HubConfig {
        listen,
        state_dir,
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: None,
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: Some(tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT),
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    };

    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = taken.local_addr().unwrap();
    let folder = support::scratch("taken-port");
    let error = tether_hub::Hub::start(config(address, folder.clone()))
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains(&address.to_string()), "{error}");
    assert!(error.contains("--listen"), "{error}");
    std::fs::remove_dir_all(&folder).unwrap();

    let parent = support::scratch("read-only");
    std::fs::create_dir_all(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
    let folder = parent.join("hub");
    let error = tether_hub::Hub::start(config("127.0.0.1:0".parse().unwrap(), folder.clone()))
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains(&folder.display().to_string()), "{error}");
    assert!(error.contains("--state-dir"), "{error}");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&parent).unwrap();
}

/// `answer`'s JSON without the hub's clock, unzipped first when it says it is gzip.
fn polled_json(answer: &Answer) -> serde_json::Value {
    let mut value: serde_json::Value = match answer.header("content-encoding").as_deref() {
        Some("gzip") => {
            serde_json::from_reader(flate2::read::GzDecoder::new(&answer.body[..])).unwrap()
        }
        _ => answer.json(),
    };
    for clock in ["now", "from", "to"] {
        value.as_object_mut().unwrap().remove(clock);
    }
    value
}

#[tokio::test]
async fn gzips_only_the_two_polled_answers_for_a_request_that_takes_it() {
    let mut fleet = Fleet::start("gzip").await;
    let origin = fleet.origin();
    let setup = fleet
        .send(
            "POST",
            "/api/account",
            &[("origin", &origin), ("content-type", "application/json")],
            r#"{"action":"setup","name":"Admin","email":"admin@example.com","password":"correct horse passing"}"#,
        )
        .await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.text());
    let cookie = setup.header("set-cookie").unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let ask = async |fleet: &Fleet, path: &str, accept: Option<&str>| {
        let mut headers = vec![("cookie", cookie.as_str())];
        headers.extend(accept.map(|accept| ("accept-encoding", accept)));
        fleet.send("GET", path, &headers, Bytes::new()).await
    };
    let polled = ["/api/fleet", "/api/resources"];
    let takes_gzip = Some("br, gzip");

    // A fleet with no Macs has little to say.
    for path in polled {
        let answer = ask(&fleet, path, takes_gzip).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}");
        assert!(answer.body.len() <= 1024, "{path}: {}", answer.body.len());
        assert_eq!(answer.header("content-encoding"), None, "{path}");
        assert_eq!(answer.header("vary").unwrap(), "Accept-Encoding");
    }

    for number in 0..30 {
        fleet.add_mac(&format!("Studio Mac {number}"));
    }
    fleet.stop().await;
    let database = rusqlite::Connection::open(fleet.state_dir.join("hub.sqlite3")).unwrap();
    let minute = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 60;
    for number in 0..30 {
        database
            .execute(
                "INSERT INTO load_samples VALUES (?1, ?2, 1, 10, 20, 30, 40, 1000, 0, 4, 2)",
                rusqlite::params![format!("studio-mac-{number}"), minute as i64 - 5],
            )
            .unwrap();
        // The hub writes both in one transaction and reads only the samples of the Macs listed here.
        database
            .execute(
                "INSERT OR REPLACE INTO hosts_seen (host_id, last_seen) VALUES (?1, ?2)",
                rusqlite::params![format!("studio-mac-{number}"), (minute as i64 - 5) * 60],
            )
            .unwrap();
    }
    drop(database);
    fleet.restart().await;

    for path in polled {
        let plain = ask(&fleet, path, None).await;
        assert!(plain.body.len() > 1024, "{path}: {}", plain.body.len());
        let packed = ask(&fleet, path, takes_gzip).await;
        assert!(packed.body.len() < plain.body.len(), "{path}");
        assert_eq!(packed.header("content-encoding").unwrap(), "gzip", "{path}");
        assert_eq!(polled_json(&packed), polled_json(&plain), "{path}");
        let refused = ask(&fleet, path, Some("gzip;q=0, br")).await;
        assert_eq!(polled_json(&refused), polled_json(&plain), "{path}");
        assert_eq!(plain.header("content-encoding"), None, "{path}");
        assert_eq!(refused.header("content-encoding"), None, "{path}");
        for answer in [&plain, &packed, &refused] {
            assert_eq!(answer.status, StatusCode::OK);
            assert_eq!(answer.header("vary").unwrap(), "Accept-Encoding");
            assert_eq!(answer.header("cache-control").unwrap(), "no-store");
            assert_eq!(answer.header("content-type").unwrap(), "application/json");
            only_hub_headers(answer, &[]);
        }
    }

    for (path, cookie, status) in [
        ("/api/fleet", "", StatusCode::UNAUTHORIZED),
        ("/api/resources?range=2d", &cookie, StatusCode::BAD_REQUEST),
    ] {
        let headers = [("cookie", cookie), ("accept-encoding", "gzip")];
        let answer = fleet.send("GET", path, &headers, Bytes::new()).await;
        assert_eq!(answer.status, status, "{path}");
        assert_eq!(answer.header("content-encoding"), None, "{path}");
        assert!(answer.json()["error"].is_string(), "{path}");
    }

    // Invitations make the account answer long enough to have been compressed.
    for number in 0..10 {
        let invite =
            format!(r#"{{"action":"invite","role":"qa","email":"tester-{number}@example.com"}}"#);
        let headers = [
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
            ("cookie", cookie.as_str()),
        ];
        let invited = fleet.send("POST", "/api/account", &headers, invite).await;
        assert_eq!(invited.status, StatusCode::OK, "{}", invited.text());
    }
    let other = ask(&fleet, "/api/account", takes_gzip).await;
    assert_eq!(other.status, StatusCode::OK);
    assert!(other.body.len() > 1024, "{}", other.body.len());
    assert_eq!(other.header("content-encoding"), None);
    assert!(other.json().is_object());
    fleet.stop().await;
}
