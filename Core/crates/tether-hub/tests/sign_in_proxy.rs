//! People signing in through a sign-in proxy in front of the hub: the proxy puts a signed token
//! in a header of every request, and the hub opens sessions for the accounts the tokens name.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use futures_util::StreamExt;
use http::StatusCode;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, WAIT};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const HEADER: &str = "x-auth-token";
const ISSUER: &str = "https://sso.example.com";
const AUDIENCE: &str = "tether-test";
const PASSWORD: &str = "correct horse passing";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// The proxy's signing key.
struct Signer {
    id: String,
    pair: EcdsaKeyPair,
}

impl Signer {
    fn new(id: &str) -> Self {
        let random = SystemRandom::new();
        let document =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, document.as_ref(), &random)
                .unwrap();
        Self {
            id: id.to_owned(),
            pair,
        }
    }

    fn jwk(&self) -> Value {
        let point = self.pair.public_key().as_ref();
        json!({
            "kty": "EC", "crv": "P-256", "use": "sig", "alg": "ES256", "kid": self.id,
            "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        })
    }

    fn sign_raw(&self, header: &Value, claims: &Value) -> String {
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .pair
            .sign(&SystemRandom::new(), signed.as_bytes())
            .unwrap();
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }

    /// A token for `subject` with `email`, good for `seconds`, with `extra` claims over the usual.
    fn token(&self, subject: &str, email: &str, seconds: i64, extra: Value) -> String {
        let mut claims = json!({
            "iss": ISSUER, "aud": [AUDIENCE], "sub": subject, "email": email,
            "iat": now(), "exp": now() + seconds,
        });
        for (name, value) in extra.as_object().unwrap() {
            claims[name] = value.clone();
        }
        self.sign_raw(
            &json!({"alg": "ES256", "kid": self.id, "typ": "JWT"}),
            &claims,
        )
    }
}

/// A key server on loopback that counts what it serves.
struct KeyServer {
    url: String,
    served: Arc<AtomicU64>,
}

impl KeyServer {
    async fn start(keys: Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/keys", listener.local_addr().unwrap());
        let served = Arc::new(AtomicU64::new(0));
        let count = served.clone();
        let body = keys.to_string();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let body = body.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => request.extend_from_slice(&buffer[..read]),
                        }
                    }
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(body.as_bytes()).await;
                });
            }
        });
        Self { url, served }
    }
}

fn write_settings(folder: &Path, settings: &Value) {
    let file = folder.join("sign-in-proxy.json");
    let partial = folder.join("sign-in-proxy.json.new");
    std::fs::write(&partial, settings.to_string()).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, &file).unwrap();
}

fn settings(keys_url: &str, new_people: Value) -> Value {
    json!({
        "version": 1,
        "header": HEADER,
        "keys_url": keys_url,
        "issuer": ISSUER,
        "audience": AUDIENCE,
        "sign_in_url": "https://sso.example.com/sign-in?return={path}",
        "sign_out_url": "https://sso.example.com/sign-out",
        "new_people": new_people,
    })
}

struct Proxied {
    fleet: Fleet,
    signer: Signer,
    keys: KeyServer,
    /// The session cookie of the administrator, admin@example.com, once the hub is set up.
    admin: Option<String>,
}

/// A hub with an administrator, behind a sign-in proxy whose rules let anyone at example.com in
/// as a developer, unless `new_people` says otherwise.
async fn hub(name: &str, new_people: Option<Value>) -> Proxied {
    let mut proxied = hub_without_administrator(name, new_people).await;
    proxied.admin = Some(proxied.set_up().await);
    proxied
}

/// The same hub before anyone set it up: it has only its shared invitation link.
async fn hub_without_administrator(name: &str, new_people: Option<Value>) -> Proxied {
    let signer = Signer::new("proxy-key");
    let keys = KeyServer::start(json!({ "keys": [signer.jwk()] })).await;
    let rules = new_people
        .unwrap_or_else(|| json!([{ "email_domain": "example.com", "role": "developer" }]));
    let file = settings(&keys.url, rules);
    let fleet =
        Fleet::start_with_page(name, |config| write_settings(&config.state_dir, &file)).await;
    Proxied {
        fleet,
        signer,
        keys,
        admin: None,
    }
}

impl Proxied {
    /// `GET path` as a browser behind the proxy: with `token` in the proxy's header and `cookie`.
    async fn get(&self, path: &str, token: Option<&str>, cookie: Option<&str>) -> Answer {
        let mut headers = vec![];
        headers.extend(token.map(|token| (HEADER, token)));
        headers.extend(cookie.map(|cookie| ("cookie", cookie)));
        self.fleet.send("GET", path, &headers, Bytes::new()).await
    }

    async fn post(
        &self,
        path: &str,
        token: Option<&str>,
        cookie: Option<&str>,
        body: Value,
    ) -> Answer {
        let origin = self.fleet.origin();
        let mut headers = vec![
            ("origin", origin.as_str()),
            ("content-type", "application/json"),
        ];
        headers.extend(token.map(|token| (HEADER, token)));
        headers.extend(cookie.map(|cookie| ("cookie", cookie)));
        self.fleet
            .send("POST", path, &headers, body.to_string())
            .await
    }

    /// The administrator's session cookie.
    async fn administrator(&self) -> String {
        self.admin.clone().unwrap()
    }

    /// Sets the hub up with its administrator, with a password, on loopback, as the setup page
    /// does, and returns their cookie.
    async fn set_up(&self) -> String {
        let answer = self
            .post(
                "/api/account",
                None,
                None,
                json!({"action":"setup", "name":"Admin", "email":"admin@example.com", "password":PASSWORD}),
            )
            .await;
        cookie(&answer).unwrap_or_else(|| panic!("{}", answer.text()))
    }

    /// A member with a password, invited by the administrator as `role`; returns their id.
    async fn member_with_password(&self, email: &str, role: &str) -> String {
        let admin = self.administrator().await;
        let link = self
            .post(
                "/api/account",
                None,
                Some(&admin),
                json!({"action":"invite","role":role,"email":email}),
            )
            .await
            .json();
        let secret = link["link"]
            .as_str()
            .unwrap()
            .split_once('#')
            .unwrap()
            .1
            .to_owned();
        let joined = self
            .post(
                "/api/account",
                None,
                None,
                json!({"action":"accept","name":"Member","secret":secret,"password":PASSWORD}),
            )
            .await;
        let session = cookie(&joined).unwrap_or_else(|| panic!("{}", joined.text()));
        self.get("/api/account", None, Some(&session)).await.json()["profile"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `POST /api/account` with `body` and what the browser sends, which must succeed.
    async fn change_account(
        &self,
        token: Option<&str>,
        cookie: Option<&str>,
        body: Value,
    ) -> Answer {
        let answer = self.post("/api/account", token, cookie, body).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        answer
    }

    /// Links the sign-in of `token` to the account `session` is signed in to.
    async fn link(&self, token: &str, session: &str) -> Answer {
        self.post(
            "/api/account/sign-in-proxy",
            Some(token),
            Some(session),
            json!({"action": "link", "password": PASSWORD}),
        )
        .await
    }

    /// The administrator changes the role of the member with `id`.
    async fn change_role(&self, id: &str, role: &str) {
        let admin = self.administrator().await;
        let answer = self
            .post(
                "/api/account",
                None,
                Some(&admin),
                json!({"action": "role", "id": id, "role": role}),
            )
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    }
}

/// The `Set-Cookie` of an answer for cookie `name`.
fn set_cookie(answer: &Answer, name: &str) -> Option<String> {
    answer
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&format!("{name}=")))
        .map(str::to_owned)
}

/// The session cookie an answer sets, as a `Cookie` header.
fn cookie(answer: &Answer) -> Option<String> {
    let header = set_cookie(answer, "tether-hub")?;
    let pair = header.split(';').next()?.to_owned();
    (!pair.ends_with('=')).then_some(pair)
}

/// The signed-out mark an answer sets, as a `Cookie` pair, or "" when it clears it.
fn mark(answer: &Answer) -> Option<String> {
    let header = set_cookie(answer, "tether-hub-signed-out")?;
    assert!(
        header.contains("HttpOnly") && header.contains("SameSite=Lax"),
        "{header}"
    );
    let pair = header.split(';').next()?.to_owned();
    Some(if pair.ends_with('=') {
        String::new()
    } else {
        pair
    })
}

fn max_age(answer: &Answer) -> i64 {
    let header = set_cookie(answer, "tether-hub").unwrap();
    header
        .split("; ")
        .find_map(|part| part.strip_prefix("Max-Age="))
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_person_the_rules_let_in_gets_a_session_that_ends_with_their_token() {
    let proxied = hub("proxy-session", None).await;
    let token = proxied.signer.token(
        "person-1",
        "Dev@Example.com",
        300,
        json!({"name": "Dev One"}),
    );
    let answer = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let account = answer.json();
    assert_eq!(account["profile"]["email"], "dev@example.com");
    assert_eq!(account["profile"]["name"], "Dev One");
    assert_eq!(account["profile"]["role"], "developer");
    assert_eq!(account["proxySession"], true);
    assert!(
        (300..=361).contains(&account["sessionEndsIn"].as_i64().unwrap()),
        "{account}"
    );
    assert_eq!(account["signOutUrl"], "https://sso.example.com/sign-out");
    // A shared cache in front must not keep an answer with a session cookie.
    assert_eq!(answer.header("cache-control").as_deref(), Some("no-store"));
    // The session lasts as long as the token, with a minute's leeway.
    let seconds = max_age(&answer);
    assert!((300..=361).contains(&seconds), "{seconds}");
    let session = cookie(&answer).unwrap();

    // The cookie alone works, as for any session.
    let alone = proxied
        .get("/api/account", None, Some(&session))
        .await
        .json();
    assert_eq!(alone["profile"]["email"], "dev@example.com");
    // The same token without the cookie, as the browser's first requests sent together would
    // be, gets the same session.
    let again = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(cookie(&again).unwrap(), session);
    // A token a few seconds newer, as a proxy that signs every request sends, moves nothing:
    // no cookie, no write.
    let slightly = proxied
        .signer
        .token("person-1", "dev@example.com", 310, json!({}));
    let unchanged = proxied
        .get("/api/account", Some(&slightly), Some(&session))
        .await;
    assert_eq!(unchanged.json()["profile"]["email"], "dev@example.com");
    assert!(unchanged.header("set-cookie").is_none());
    // A newer token for the same person extends the session, and no new one opens.
    let newer = proxied
        .signer
        .token("person-1", "dev@example.com", 900, json!({}));
    let extended = proxied
        .get("/api/account", Some(&newer), Some(&session))
        .await;
    assert_eq!(cookie(&extended).unwrap(), session);
    assert!(max_age(&extended) > 600);
    // One fetch of the keys, when the hub started.
    assert_eq!(proxied.keys.served.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn each_refused_token_says_why_and_opens_nothing() {
    let proxied = hub("proxy-refusals", None).await;
    let signer = &proxied.signer;
    let stranger = Signer::new("proxy-key");
    let unknown = Signer::new("rotated-key");
    let claims = |extra: Value| {
        let mut claims = json!({
            "iss": ISSUER, "aud": AUDIENCE, "sub": "person-2", "email": "dev@example.com",
            "exp": now() + 300,
        });
        for (name, value) in extra.as_object().unwrap() {
            claims[name] = value.clone();
        }
        claims
    };
    let es256 = json!({"alg": "ES256", "kid": "proxy-key"});
    let cases = [
        (
            signer.token("p", "dev@example.com", -120, json!({})),
            "expired",
        ),
        (
            signer.token("p", "dev@example.com", 300, json!({"nbf": now() + 600})),
            "not_yet_valid",
        ),
        (
            signer.token(
                "p",
                "dev@example.com",
                300,
                json!({"iss": "https://other.example.com"}),
            ),
            "wrong_issuer",
        ),
        (
            signer.token("p", "dev@example.com", 300, json!({"aud": "another-app"})),
            "wrong_audience",
        ),
        (
            signer.sign_raw(
                &json!({"alg": "HS256", "kid": "proxy-key"}),
                &claims(json!({})),
            ),
            "algorithm",
        ),
        (
            signer.sign_raw(&json!({"alg": "none"}), &claims(json!({}))),
            "algorithm",
        ),
        (
            signer.sign_raw(
                &json!({"alg": "ES256", "kid": "proxy-key", "crit": ["exp"]}),
                &claims(json!({})),
            ),
            "malformed",
        ),
        (
            signer.sign_raw(&es256, &claims(json!({"email_verified": false}))),
            "malformed",
        ),
        (
            signer.sign_raw(&es256, &claims(json!({"sub": ""}))),
            "malformed",
        ),
        (
            unknown.token("p", "dev@example.com", 300, json!({})),
            "unknown_key",
        ),
        (
            stranger.token("p", "dev@example.com", 300, json!({})),
            "bad_signature",
        ),
        ("not.a.token".to_owned(), "malformed"),
        (
            format!("{}=", signer.token("p", "dev@example.com", 300, json!({}))),
            "malformed",
        ),
        (
            signer.token("p", "dev@elsewhere.example.org", 300, json!({})),
            "not_invited",
        ),
    ];
    for (token, reason) in cases {
        let answer = proxied
            .get("/api/account?path=%2Fh%2Fstudio-mac%2F", Some(&token), None)
            .await;
        assert_eq!(answer.status, StatusCode::OK);
        assert!(answer.header("set-cookie").is_none(), "{reason}");
        let account = answer.json();
        assert!(account.get("profile").is_none(), "{reason}");
        assert_eq!(account["reason"], reason, "{token}");
        assert_eq!(
            account["signInUrl"],
            "https://sso.example.com/sign-in?return=%2Fh%2Fstudio-mac%2F"
        );
    }
    // The header given twice.
    let token = signer.token("p", "dev@example.com", 300, json!({}));
    let answer = proxied
        .fleet
        .send(
            "GET",
            "/api/account",
            &[(HEADER, &token), (HEADER, &token)],
            Bytes::new(),
        )
        .await;
    assert_eq!(answer.json()["reason"], "malformed");
    assert!(answer.header("set-cookie").is_none());
    // A path off this hub goes back to the start page.
    let answer = proxied
        .get("/api/account?path=https%3A%2F%2Fexample.com%2F", None, None)
        .await
        .json();
    assert_eq!(
        answer["signInUrl"],
        "https://sso.example.com/sign-in?return=%2F"
    );
    assert!(answer.get("reason").is_none());
    // The unknown key id was not fetched again within the minute.
    assert_eq!(proxied.keys.served.load(Ordering::SeqCst), 1);
    // Nobody joined.
    let admin = proxied.administrator().await;
    let people = proxied.get("/api/account", None, Some(&admin)).await.json();
    assert_eq!(people["members"].as_array().unwrap().len(), 1, "{people}");
}

#[tokio::test]
async fn a_hub_token_or_a_cross_site_post_is_never_judged_by_the_proxy_header() {
    let proxied = hub("proxy-other-credentials", None).await;
    let token = proxied
        .signer
        .token("person-3", "dev@example.com", 300, json!({}));
    let with_bearer = proxied
        .fleet
        .send(
            "GET",
            "/api/account",
            &[(HEADER, &token), ("authorization", "Bearer some-hub-token")],
            Bytes::new(),
        )
        .await;
    assert!(with_bearer.header("set-cookie").is_none());
    assert!(with_bearer.json().get("profile").is_none());
    // An Authorization header the proxy adds on its own is dropped, and the token counts.
    for added in ["Basic dXNlcjpwYXNz".to_owned(), format!("Bearer {token}")] {
        let answer = proxied
            .fleet
            .send(
                "GET",
                "/api/account",
                &[(HEADER, &token), ("authorization", &added)],
                Bytes::new(),
            )
            .await;
        assert!(cookie(&answer).is_some(), "{added}: {}", answer.text());
    }
    // A request another site caused is not signed in, unless it opens a page of its own.
    let other = proxied
        .signer
        .token("person-x", "x@example.com", 300, json!({}));
    for (mode, destination) in [
        ("cors", "empty"),
        ("no-cors", "image"),
        ("navigate", "iframe"),
        ("navigate", "embed"),
    ] {
        let answer = proxied
            .fleet
            .send(
                "GET",
                "/api/account",
                &[
                    (HEADER, &other),
                    ("sec-fetch-site", "cross-site"),
                    ("sec-fetch-mode", mode),
                    ("sec-fetch-dest", destination),
                ],
                Bytes::new(),
            )
            .await;
        assert!(answer.header("set-cookie").is_none(), "{destination}");
        assert!(answer.json().get("profile").is_none());
    }
    let navigation = proxied
        .fleet
        .send(
            "GET",
            "/api/account",
            &[
                (HEADER, &other),
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document"),
            ],
            Bytes::new(),
        )
        .await;
    assert!(cookie(&navigation).is_some());
    let cross_site = proxied
        .fleet
        .send(
            "POST",
            "/api/account/sign-in-proxy",
            &[
                (HEADER, &token),
                ("origin", "https://elsewhere.example.com"),
                ("content-type", "application/json"),
            ],
            r#"{"action":"sign_in"}"#,
        )
        .await;
    assert_eq!(cross_site.status, StatusCode::FORBIDDEN);
    assert!(cross_site.header("set-cookie").is_none());
}

#[tokio::test]
async fn a_cookie_and_a_token_of_different_people_leave_the_token_s_person_signed_in() {
    let proxied = hub("proxy-two-people", None).await;
    let first = proxied
        .signer
        .token("person-a", "a@example.com", 300, json!({}));
    let second = proxied
        .signer
        .token("person-b", "b@example.com", 300, json!({}));
    let a = cookie(&proxied.get("/api/account", Some(&first), None).await).unwrap();
    let answer = proxied.get("/api/account", Some(&second), Some(&a)).await;
    assert_eq!(answer.json()["profile"]["email"], "b@example.com");
    let b = cookie(&answer).unwrap();
    assert_ne!(a, b);
    // A's session ended.
    let gone = proxied.get("/api/account", None, Some(&a)).await.json();
    assert!(gone.get("profile").is_none());

    // A refused token ends a session the proxy opened, and clears the cookie.
    let outsider = proxied
        .signer
        .token("person-c", "c@elsewhere.example.org", 300, json!({}));
    let refused = proxied.get("/api/account", Some(&outsider), Some(&b)).await;
    assert_eq!(refused.json()["reason"], "not_invited");
    assert!(refused.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert!(
        proxied
            .get("/api/account", None, Some(&b))
            .await
            .json()
            .get("profile")
            .is_none()
    );
}

#[tokio::test]
async fn an_administrator_links_their_sign_in_only_with_their_password() {
    let proxied = hub("proxy-admin-link", None).await;
    let admin = proxied.administrator().await;
    let token = proxied
        .signer
        .token("admin-sso", "admin@example.com", 300, json!({}));
    // Same email as the administrator: not linked on its own, and the password session goes on.
    let answer = proxied
        .get("/api/account", Some(&token), Some(&admin))
        .await;
    let account = answer.json();
    assert_eq!(account["reason"], "needs_link");
    assert_eq!(account["profile"]["role"], "admin");
    assert_eq!(account["proxySession"], false);
    assert!(answer.header("set-cookie").is_none());
    let alone = proxied.get("/api/account", Some(&token), None).await;
    assert!(alone.json().get("profile").is_none());
    assert!(alone.header("set-cookie").is_none());

    let link = |password: &str| {
        proxied.post(
            "/api/account/sign-in-proxy",
            Some(&token),
            Some(&admin),
            json!({"action": "link", "password": password}),
        )
    };
    assert_eq!(
        link("wrong password").await.status,
        StatusCode::UNAUTHORIZED
    );
    let linked = link(PASSWORD).await;
    assert_eq!(linked.status, StatusCode::OK, "{}", linked.text());
    assert_eq!(linked.json()["linked"], true);
    // Now the token alone signs the administrator in.
    let answer = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(answer.json()["profile"]["role"], "admin");
    assert_eq!(answer.json()["proxySession"], true);
    assert!(cookie(&answer).is_some());

    // Unlinked, it no longer does.
    let unlinked = proxied
        .post(
            "/api/account/sign-in-proxy",
            None,
            Some(&admin),
            json!({"action": "unlink", "password": PASSWORD}),
        )
        .await;
    assert_eq!(unlinked.json()["unlinked"], 1);
    let fresh = proxied
        .signer
        .token("admin-sso", "admin@example.com", 400, json!({}));
    assert_eq!(
        proxied.get("/api/account", Some(&fresh), None).await.json()["reason"],
        "needs_link"
    );
}

#[tokio::test]
async fn leaving_ends_the_session_and_the_token_opens_none_until_the_person_asks() {
    let proxied = hub("proxy-leave", None).await;
    let token = proxied
        .signer
        .token("person-l", "leaver@example.com", 300, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let left = proxied
        .post("/api/leave", Some(&token), Some(&session), json!({}))
        .await;
    assert_eq!(left.status, StatusCode::OK);
    assert!(
        set_cookie(&left, "tether-hub")
            .unwrap()
            .contains("Max-Age=0")
    );
    let signed_out = mark(&left).unwrap();
    assert!(!signed_out.is_empty());
    // The proxy goes on sending tokens, a new one for each request, but none opens a session
    // in this browser.
    for seconds in [300, 301, 302] {
        let newer = proxied
            .signer
            .token("person-l", "leaver@example.com", seconds, json!({}));
        let after = proxied
            .get("/api/account", Some(&newer), Some(&signed_out))
            .await;
        assert!(after.header("set-cookie").is_none());
        assert!(after.json().get("profile").is_none());
    }
    assert!(
        proxied
            .get("/api/account", None, Some(&session))
            .await
            .json()
            .get("profile")
            .is_none()
    );
    // Another person's token in the same browser is not held back.
    let other = proxied
        .signer
        .token("person-o", "other@example.com", 300, json!({}));
    assert!(
        cookie(
            &proxied
                .get("/api/account", Some(&other), Some(&signed_out))
                .await
        )
        .is_some()
    );
    // Asking to sign in clears the mark, also without a token, so that the page can do that
    // first and then open the sign-in address.
    let cleared = proxied
        .post(
            "/api/account/sign-in-proxy",
            None,
            Some(&signed_out),
            json!({"action": "sign_in"}),
        )
        .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.text());
    assert_eq!(cleared.json()["signedIn"], false);
    assert_eq!(mark(&cleared).unwrap(), "");
    // With a token, the session opens at once.
    let back = proxied
        .post(
            "/api/account/sign-in-proxy",
            Some(&token),
            Some(&signed_out),
            json!({"action": "sign_in"}),
        )
        .await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text());
    assert_eq!(back.json()["signedIn"], true);
    assert_eq!(mark(&back).unwrap(), "");
    let again = cookie(&back).unwrap();
    assert_ne!(again, session);
    assert_eq!(
        proxied.get("/api/account", None, Some(&again)).await.json()["profile"]["email"],
        "leaver@example.com"
    );
}

#[tokio::test]
async fn a_removed_member_stays_out_until_invited_again() {
    let proxied = hub("proxy-removed", None).await;
    let admin = proxied.administrator().await;
    let token = proxied
        .signer
        .token("person-r", "removed@example.com", 300, json!({}));
    let member = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let id = proxied
        .get("/api/account", None, Some(&member))
        .await
        .json()["profile"]["id"]
        .clone();
    let removed = proxied
        .post(
            "/api/account",
            None,
            Some(&admin),
            json!({"action": "remove", "id": id}),
        )
        .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.text());
    assert!(
        proxied
            .get("/api/account", None, Some(&member))
            .await
            .json()
            .get("profile")
            .is_none()
    );
    // The rule would let the email in, but the person was removed.
    let fresh = proxied
        .signer
        .token("person-r", "removed@example.com", 400, json!({}));
    let answer = proxied.get("/api/account", Some(&fresh), None).await;
    assert_eq!(answer.json()["reason"], "removed");
    assert!(answer.header("set-cookie").is_none());
    // Invited again, they get in.
    let invited = proxied
        .post(
            "/api/account",
            None,
            Some(&admin),
            json!({"action": "invite", "role": "qa", "email": "removed@example.com"}),
        )
        .await;
    assert_eq!(invited.status, StatusCode::OK, "{}", invited.text());
    let answer = proxied.get("/api/account", Some(&fresh), None).await;
    assert_eq!(answer.json()["profile"]["role"], "qa", "{}", answer.text());
}

#[tokio::test]
async fn without_rules_only_invited_people_get_in() {
    let proxied = hub("proxy-invited-only", Some(json!([]))).await;
    let admin = proxied.administrator().await;
    let token = proxied
        .signer
        .token("person-i", "invited@example.com", 300, json!({}));
    assert_eq!(
        proxied.get("/api/account", Some(&token), None).await.json()["reason"],
        "not_invited"
    );
    proxied
        .post(
            "/api/account",
            None,
            Some(&admin),
            json!({"action": "invite", "role": "viewer", "email": "invited@example.com"}),
        )
        .await;
    let answer = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(answer.json()["profile"]["role"], "viewer");
    // The invitation was used up.
    let pending = proxied.get("/api/account", None, Some(&admin)).await.json();
    assert!(
        pending["invitations"].as_array().unwrap().is_empty(),
        "{pending}"
    );
}

#[tokio::test]
async fn first_sign_ins_sent_together_make_one_account_and_one_session() {
    let proxied = hub("proxy-together", None).await;
    let token = proxied
        .signer
        .token("person-t", "together@example.com", 300, json!({}));
    let view = Fleet::view(proxied.fleet.address);
    let answers = futures_util::future::join_all((0..8).map(|_| {
        let token = token.clone();
        async move {
            view.send("GET", "/api/account", &[(HEADER, &token)], Bytes::new())
                .await
        }
    }))
    .await;
    let cookies: std::collections::HashSet<_> = answers
        .iter()
        .map(|answer| cookie(answer).unwrap())
        .collect();
    assert_eq!(cookies.len(), 1);
    // Another token of the same person, also at once: the same account.
    let tokens: Vec<_> = (0..4)
        .map(|n| {
            proxied
                .signer
                .token("person-t", "together@example.com", 300 + n, json!({}))
        })
        .collect();
    let ids = futures_util::future::join_all(tokens.iter().map(|token| async move {
        view.send("GET", "/api/account", &[(HEADER, token)], Bytes::new())
            .await
            .json()["profile"]["id"]
            .clone()
    }))
    .await;
    assert!(
        ids.iter().all(|id| *id == ids[0] && id.is_string()),
        "{ids:?}"
    );
}

#[tokio::test]
async fn a_session_ends_when_its_token_does_and_closes_its_connections() {
    let proxied = hub("proxy-expiry", None).await;
    let page = PageServer::start("test").await;
    let mac = proxied.fleet.add_mac("Studio Mac");
    let _connection = proxied
        .fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    // Expired 52 seconds ago: within the minute's leeway for eight more seconds.
    let token = proxied
        .signer
        .token("person-e", "expiring@example.com", -52, json!({}));
    let answer = proxied.get("/api/account", Some(&token), None).await;
    assert!(max_age(&answer) <= 8, "{}", answer.text());
    let session = cookie(&answer).unwrap();
    let mut socket = proxied
        .fleet
        .socket("/h/studio-mac/ws", Some(&session), None)
        .await
        .unwrap();
    let ended = tokio::time::timeout(WAIT, socket.next()).await.unwrap();
    assert!(!matches!(ended, Some(Ok(message)) if !message.is_close()));
    assert!(
        proxied
            .get("/api/account", None, Some(&session))
            .await
            .json()
            .get("profile")
            .is_none()
    );
}

#[tokio::test]
async fn a_newer_token_keeps_the_session_and_its_connections_open_past_the_first_one_s_end() {
    let proxied = hub("proxy-extended", None).await;
    let page = PageServer::start("test").await;
    let mac = proxied.fleet.add_mac("Studio Mac");
    let _connection = proxied
        .fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    let token = proxied
        .signer
        .token("person-k", "kept@example.com", -52, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let mut socket = proxied
        .fleet
        .socket("/h/studio-mac/ws", Some(&session), None)
        .await
        .unwrap();
    // The page asks the hub again before the end, through the proxy, with a newer token.
    let newer = proxied
        .signer
        .token("person-k", "kept@example.com", 300, json!({}));
    let account = proxied
        .get("/api/account", Some(&newer), Some(&session))
        .await
        .json();
    assert!(
        account["sessionEndsIn"].as_i64().unwrap() > 300,
        "{account}"
    );
    // Past the first token's end, the connection is still open.
    let quiet = tokio::time::timeout(Duration::from_secs(12), socket.next()).await;
    assert!(quiet.is_err(), "{quiet:?}");
}

#[tokio::test]
async fn a_damaged_settings_file_keeps_sessions_and_opens_no_new_ones() {
    let proxied = hub("proxy-damaged", None).await;
    let token = proxied
        .signer
        .token("person-d", "kept@example.com", 300, json!({}));
    let kept = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let folder = proxied.fleet.state_dir.clone();
    let file = folder.join("sign-in-proxy.json");
    std::fs::write(&file, b"{ not json").unwrap();
    // The hub reads the file again within a second or two.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let answer = proxied.get("/api/account", Some(&token), Some(&kept)).await;
    assert_eq!(answer.json()["profile"]["email"], "kept@example.com");
    let newcomer = proxied
        .signer
        .token("person-n", "new@example.com", 300, json!({}));
    let answer = proxied.get("/api/account", Some(&newcomer), None).await;
    assert!(answer.header("set-cookie").is_none());
    assert!(answer.json().get("profile").is_none());

    // Readable by others it is no better; made private in place, it is read again.
    let good = settings(
        &proxied.keys.url,
        json!([{ "email_domain": "example.com", "role": "developer" }]),
    );
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(&file, good.to_string()).unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let answer = proxied.get("/api/account", Some(&newcomer), None).await;
    assert!(cookie(&answer).is_none(), "{}", answer.text());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let deadline = tokio::time::Instant::now() + WAIT;
    while cookie(&proxied.get("/api/account", Some(&newcomer), None).await).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "chmod 600 was not noticed"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Damaged again and replaced, newcomers get in as well.
    std::fs::write(&file, b"{ not json").unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let newcomer = proxied
        .signer
        .token("person-m", "newer@example.com", 300, json!({}));
    write_settings(
        &folder,
        &settings(
            &proxied.keys.url,
            json!([{ "email_domain": "example.com", "role": "developer" }]),
        ),
    );
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let answer = proxied.get("/api/account", Some(&newcomer), None).await;
        if cookie(&answer).is_some() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{}", answer.text());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test]
async fn a_hub_with_an_unreadable_settings_file_does_not_start() {
    let folder = support::scratch("proxy-unreadable");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("sign-in-proxy.json");
    std::fs::write(&file, b"{}").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let config = tether_hub::HubConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        state_dir: folder.clone(),
        public_origin: None,
        trusted_proxies: Default::default(),
        web_root: None,
        session_grace: tether_hub_link::sessions::DEFAULT_GRACE,
        load_limit: None,
        agent_devices: None,
        upload_window: tether_hub::UPLOAD_RATE_WINDOW,
        settings: Default::default(),
        operations: Default::default(),
    };
    let failure = tether_hub::Hub::start(config)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(failure.contains("chmod 600"), "{failure}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn a_newer_token_moves_the_session_s_end_only_by_half_a_minute_or_more() {
    let proxied = hub("proxy-step", None).await;
    let first = proxied
        .signer
        .token("person-s", "step@example.com", 300, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&first), None).await).unwrap();
    // Ten seconds more: the session keeps its end, and no cookie is set again.
    let close = proxied
        .signer
        .token("person-s", "step@example.com", 310, json!({}));
    let answer = proxied
        .get("/api/account", Some(&close), Some(&session))
        .await;
    assert!(cookie(&answer).is_none());
    assert!(answer.json()["sessionEndsIn"].as_i64().unwrap() <= 361);
    // A hundred seconds more moves it, with the same cookie.
    let later = proxied
        .signer
        .token("person-s", "step@example.com", 400, json!({}));
    let answer = proxied
        .get("/api/account", Some(&later), Some(&session))
        .await;
    assert_eq!(cookie(&answer).as_deref(), Some(session.as_str()));
    assert!((400..=461).contains(&max_age(&answer)));
}

#[tokio::test]
async fn a_hub_without_an_administrator_lets_nobody_in_and_can_still_be_set_up() {
    let proxied = hub_without_administrator(
        "proxy-not-set-up",
        Some(json!([{ "email_domain": "example.com", "role": "viewer" }])),
    )
    .await;
    // A browser that joined with the shared invitation link keeps its session.
    let joined = proxied.fleet.join().await;
    let token = proxied
        .signer
        .token("person-v", "viewer@example.com", 300, json!({}));
    let answer = proxied
        .get("/api/account", Some(&token), Some(&joined))
        .await;
    assert_eq!(answer.json()["reason"], "not_set_up", "{}", answer.text());
    assert!(set_cookie(&answer, "tether-hub").is_none());
    assert_eq!(
        proxied.fleet.get("/api/fleet", &joined).await.status,
        StatusCode::OK
    );
    let alone = proxied.get("/api/account", Some(&token), None).await.json();
    assert_eq!(alone["reason"], "not_set_up");
    assert_eq!(alone["initialized"], false, "{alone}");
    // Nobody took the hub: it can still be set up, and then the rule lets the person in.
    proxied.set_up().await;
    let answer = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(
        answer.json()["profile"]["role"],
        "viewer",
        "{}",
        answer.text()
    );
}

#[tokio::test]
async fn the_admin_rule_for_one_email_makes_the_first_administrator() {
    let proxied = hub_without_administrator(
        "proxy-first-admin",
        Some(json!([
            { "email_domain": "example.com", "role": "viewer" },
            { "email": "lead@example.com", "role": "admin" },
        ])),
    )
    .await;
    let joined = proxied.fleet.join().await;
    let viewer = proxied
        .signer
        .token("person-v", "viewer@example.com", 300, json!({}));
    assert_eq!(
        proxied
            .get("/api/account", Some(&viewer), None)
            .await
            .json()["reason"],
        "not_set_up"
    );
    // The rule needs an address someone verified.
    let unverified = proxied
        .signer
        .token("person-lead", "lead@example.com", 300, json!({}));
    let account = proxied.get("/api/account", Some(&unverified), None).await;
    assert_eq!(account.json()["reason"], "email_not_verified");
    assert!(cookie(&account).is_none());
    let lead = proxied.signer.token(
        "person-lead",
        "lead@example.com",
        300,
        json!({"email_verified": true}),
    );
    let account = proxied.get("/api/account", Some(&lead), None).await.json();
    assert_eq!(account["profile"]["role"], "admin", "{account}");
    assert_eq!(account["proxySession"], true);
    // The hub is set up now, as after admin init: no second setup.
    let setup = proxied
        .post(
            "/api/account",
            None,
            None,
            json!({"action":"setup", "name":"Admin", "email":"admin@example.com", "password":PASSWORD}),
        )
        .await;
    assert!(cookie(&setup).is_none(), "{}", setup.text());
    // Like admin init, the first administrator ends the shared invitation's sessions.
    assert_eq!(
        proxied.fleet.get("/api/fleet", &joined).await.status,
        StatusCode::UNAUTHORIZED
    );
    // The rule's administrator keeps their sign-in, and the viewer rule applies from now on.
    let again = proxied
        .signer
        .token("person-lead", "lead@example.com", 400, json!({}));
    assert_eq!(
        proxied.get("/api/account", Some(&again), None).await.json()["profile"]["role"],
        "admin"
    );
    assert_eq!(
        proxied
            .get("/api/account", Some(&viewer), None)
            .await
            .json()["profile"]["role"],
        "viewer"
    );
}

#[tokio::test]
async fn a_member_made_administrator_must_confirm_a_sign_in_linked_by_email() {
    let proxied = hub("proxy-promotion", None).await;
    let id = proxied
        .member_with_password("promoted@example.com", "developer")
        .await;
    // Linked by email on the first proxy sign-in.
    let token = proxied
        .signer
        .token("person-p", "promoted@example.com", 300, json!({}));
    let first = proxied.get("/api/account", Some(&token), None).await;
    assert_eq!(first.json()["profile"]["role"], "developer");
    let session = cookie(&first).unwrap();
    proxied.change_role(&id, "admin").await;
    // The sign-in nobody confirmed no longer reaches the account, and its session ended.
    let later = proxied
        .signer
        .token("person-p", "promoted@example.com", 400, json!({}));
    let refused = proxied.get("/api/account", Some(&later), None).await;
    assert_eq!(refused.json()["reason"], "needs_link", "{}", refused.text());
    assert!(cookie(&refused).is_none());
    let old = proxied.get("/api/account", None, Some(&session)).await;
    assert!(old.json().get("profile").is_none(), "{}", old.text());
    // Linked with the password, the sign-in reaches the account again.
    let signed_in = proxied
        .post(
            "/api/account",
            None,
            None,
            json!({"action":"sign_in","email":"promoted@example.com","password":PASSWORD}),
        )
        .await;
    let password_session = cookie(&signed_in).unwrap();
    let linked = proxied
        .post(
            "/api/account/sign-in-proxy",
            Some(&later),
            Some(&password_session),
            json!({"action": "link", "password": PASSWORD}),
        )
        .await;
    assert_eq!(linked.json()["linked"], true, "{}", linked.text());
    let back = proxied.get("/api/account", Some(&later), None).await;
    assert_eq!(back.json()["profile"]["role"], "admin", "{}", back.text());
}

#[tokio::test]
async fn a_promotion_ends_the_sessions_the_proxy_opened_and_keeps_password_ones() {
    let proxied = hub("proxy-promotion-session", None).await;
    let id = proxied
        .member_with_password("rising@example.com", "developer")
        .await;
    let token = proxied
        .signer
        .token("person-r", "rising@example.com", 300, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let password_session = cookie(
        &proxied
            .post(
                "/api/account",
                None,
                None,
                json!({"action":"sign_in","email":"rising@example.com","password":PASSWORD}),
            )
            .await,
    )
    .unwrap();
    proxied.change_role(&id, "admin").await;
    // The cookie alone, without a token to judge, reaches no administrator account.
    let old = proxied.get("/api/account", None, Some(&session)).await;
    assert!(old.json().get("profile").is_none(), "{}", old.text());
    let own = proxied
        .get("/api/account", None, Some(&password_session))
        .await;
    assert_eq!(own.json()["profile"]["role"], "admin", "{}", own.text());
}

#[tokio::test]
async fn unlinking_from_the_command_line_ends_the_session_and_its_connections() {
    let proxied = hub("proxy-unlink-session", None).await;
    let page = PageServer::start("test").await;
    let mac = proxied.fleet.add_mac("Studio Mac");
    let _connection = proxied
        .fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    let token = proxied
        .signer
        .token("person-u", "unlinked@example.com", 300, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let mut socket = proxied
        .fleet
        .socket("/h/studio-mac/ws", Some(&session), None)
        .await
        .unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"))
        .args([
            "sign-in-proxy",
            "unlink",
            "unlinked@example.com",
            "--state-dir",
        ])
        .arg(&proxied.fleet.state_dir)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let old = proxied.get("/api/account", None, Some(&session)).await;
    assert!(old.json().get("profile").is_none(), "{}", old.text());
    let ended = tokio::time::timeout(WAIT, async {
        while let Some(Ok(message)) = socket.next().await {
            if message.is_close() {
                break;
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the connection stayed open");
}

#[tokio::test]
async fn a_sign_in_confirmed_while_a_member_stays_through_the_promotion() {
    let proxied = hub("proxy-confirmed", None).await;
    let id = proxied
        .member_with_password("early@example.com", "qa")
        .await;
    let token = proxied
        .signer
        .token("person-e", "early@example.com", 300, json!({}));
    let first = proxied.get("/api/account", Some(&token), None).await;
    let session = cookie(&first).unwrap();
    // Already linked by email; linking with the password confirms it.
    let confirmed = proxied
        .post(
            "/api/account/sign-in-proxy",
            Some(&token),
            Some(&session),
            json!({"action": "link", "password": PASSWORD}),
        )
        .await;
    assert_eq!(confirmed.json()["linked"], true, "{}", confirmed.text());
    proxied.change_role(&id, "admin").await;
    let later = proxied
        .signer
        .token("person-e", "early@example.com", 400, json!({}));
    let answer = proxied.get("/api/account", Some(&later), None).await;
    assert_eq!(
        answer.json()["profile"]["role"],
        "admin",
        "{}",
        answer.text()
    );
    // And it stays through later role changes.
    proxied.change_role(&id, "viewer").await;
    proxied.change_role(&id, "admin").await;
    let latest = proxied
        .signer
        .token("person-e", "early@example.com", 500, json!({}));
    let answer = proxied.get("/api/account", Some(&latest), None).await;
    assert_eq!(
        answer.json()["profile"]["role"],
        "admin",
        "{}",
        answer.text()
    );
}

#[tokio::test]
async fn a_password_reset_unlinks_every_sign_in() {
    let proxied = hub("proxy-reset", None).await;
    let admin = proxied.administrator().await;
    // Someone nobody invited links their own sign-in with the password they found out.
    let stranger = |seconds| {
        proxied.signer.token(
            "stranger",
            "stranger@elsewhere.example.org",
            seconds,
            json!({}),
        )
    };
    let linked = proxied.link(&stranger(300), &admin).await;
    assert_eq!(linked.json()["linked"], true, "{}", linked.text());
    let account = proxied.get("/api/account", None, Some(&admin)).await.json();
    // The owner sees it.
    let own = account["linkedSignIns"].as_array().unwrap();
    assert_eq!(own.len(), 1, "{account}");
    assert_eq!(own[0]["issuer"], ISSUER);
    assert_eq!(own[0]["subject"], "stranger");
    assert_eq!(own[0]["confirmed"], true);
    assert!((now() - own[0]["linked"].as_i64().unwrap()).abs() < 60);
    let inside = proxied
        .get("/api/account", Some(&stranger(310)), None)
        .await;
    assert_eq!(inside.json()["profile"]["role"], "admin");
    let session = cookie(&inside).unwrap();

    let id = account["profile"]["id"].clone();
    let reset = proxied
        .change_account(None, Some(&admin), json!({"action": "reset", "id": id}))
        .await
        .json();
    let secret = reset["link"].as_str().unwrap().split_once('#').unwrap().1;
    let back = proxied
        .change_account(
            None,
            None,
            json!({"action":"accept", "name":"", "secret":secret, "password":"another good one"}),
        )
        .await;
    for (token, cookie) in [
        (None, Some(session.as_str())),
        (Some(stranger(320)), None),
        (Some(stranger(330)), Some(session.as_str())),
    ] {
        let answer = proxied.get("/api/account", token.as_deref(), cookie).await;
        assert!(answer.json().get("profile").is_none(), "{}", answer.text());
    }
    let owner = proxied
        .get("/api/account", None, cookie(&back).as_deref())
        .await
        .json();
    assert_eq!(owner["profile"]["role"], "admin", "{owner}");
    assert_eq!(owner["linkedSignIns"], json!([]));
}

#[tokio::test]
async fn a_password_change_keeps_only_the_sign_in_it_came_with() {
    let proxied = hub("proxy-password-change", None).await;
    let admin = proxied.administrator().await;
    let token = |seconds| {
        proxied
            .signer
            .token("admin-sso", "admin@example.com", seconds, json!({}))
    };
    let linked = proxied.link(&token(300), &admin).await;
    assert_eq!(linked.json()["linked"], true, "{}", linked.text());
    let change = |current: &str, password: &str| json!({"action":"password", "current":current, "password":password});
    // Through the proxy, as themselves: the sign-in stays.
    let changed = proxied
        .change_account(
            Some(&token(310)),
            Some(&admin),
            change(PASSWORD, "the second password"),
        )
        .await;
    let session = cookie(&changed).unwrap();
    let answer = proxied.get("/api/account", Some(&token(320)), None).await;
    assert_eq!(
        answer.json()["profile"]["role"],
        "admin",
        "{}",
        answer.text()
    );
    // Without a token, it could be anyone's: it goes.
    proxied
        .change_account(
            None,
            Some(&session),
            change("the second password", "the third password"),
        )
        .await;
    let answer = proxied.get("/api/account", Some(&token(330)), None).await;
    assert_eq!(answer.json()["reason"], "needs_link", "{}", answer.text());
    assert!(cookie(&answer).is_none());
}

#[tokio::test]
async fn the_address_of_an_account_with_a_proxy_sign_in_is_not_changed_here() {
    let proxied = hub("proxy-email-change", None).await;
    let token = proxied
        .signer
        .token("person-1", "dev@example.com", 300, json!({}));
    let session = cookie(&proxied.get("/api/account", Some(&token), None).await).unwrap();
    let admin = proxied.administrator().await;
    let linked = proxied
        .signer
        .token("admin-sso", "admin@example.com", 300, json!({}));
    let answer = proxied.link(&linked, &admin).await;
    assert_eq!(answer.json()["linked"], true, "{}", answer.text());
    let body = json!({"action":"change_email", "current":PASSWORD, "email":"new@example.com"});
    for (token, session) in [(&token, &session), (&linked, &admin)] {
        let answer = proxied
            .post("/api/account", Some(token), Some(session), body.clone())
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text());
        assert!(
            answer.text().contains("company's sign-in"),
            "{}",
            answer.text()
        );
    }
}

#[tokio::test]
async fn a_removed_person_cannot_link_their_sign_in_to_someone_else_s_account() {
    let proxied = hub("proxy-removed-link", None).await;
    let admin = proxied.administrator().await;
    let token = |seconds| {
        proxied
            .signer
            .token("person-gone", "gone@example.com", seconds, json!({}))
    };
    let joined = proxied.get("/api/account", Some(&token(300)), None).await;
    let id = joined.json()["profile"]["id"].clone();
    proxied
        .change_account(None, Some(&admin), json!({"action": "remove", "id": id}))
        .await;
    let refused = proxied.link(&token(310), &admin).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text());
    assert_eq!(refused.json()["reason"], "removed");
    let answer = proxied.get("/api/account", Some(&token(320)), None).await;
    assert_eq!(answer.json()["reason"], "removed", "{}", answer.text());
}

#[tokio::test]
async fn proxy_sessions_survive_a_restart_unless_they_do_not_say_whose_they_are() {
    let mut proxied = hub("proxy-restart", None).await;
    let mut sessions = Vec::new();
    for person in ["one", "two"] {
        let token = proxied
            .signer
            .token(person, &format!("{person}@example.com"), 300, json!({}));
        let answer = proxied.get("/api/account", Some(&token), None).await;
        sessions.push(cookie(&answer).unwrap());
    }
    proxied.fleet.stop().await;
    // An older hub saved the first session without the identity.
    let file = proxied.fleet.state_dir.join("sessions.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let hash = tether_hub::secrets::hash(sessions[0].split_once('=').unwrap().1);
    let older = saved["sessions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|session| session["hash"] == hash.as_str())
        .unwrap();
    assert!(
        older
            .as_object_mut()
            .unwrap()
            .remove("proxy_identity")
            .is_some()
    );
    std::fs::write(&file, saved.to_string()).unwrap();
    proxied.fleet.restart().await;
    let first = proxied.get("/api/account", None, Some(&sessions[0])).await;
    assert!(first.json().get("profile").is_none(), "{}", first.text());
    let second = proxied.get("/api/account", None, Some(&sessions[1])).await;
    assert_eq!(
        second.json()["profile"]["email"],
        "two@example.com",
        "{}",
        second.text()
    );
}

#[tokio::test]
async fn behind_a_trusted_proxy_without_https_no_session_opens() {
    let mut proxied = hub("proxy-plain-http", None).await;
    let token = proxied
        .signer
        .token("person-h", "http@example.com", 300, json!({}));
    // A browser on the hub's own machine is signed in over plain HTTP.
    let direct = proxied.get("/api/account", Some(&token), None).await;
    assert!(cookie(&direct).is_some(), "{}", direct.text());
    proxied
        .fleet
        .restart_with(|config| {
            config.trusted_proxies.insert("127.0.0.1".parse().unwrap());
        })
        .await;
    let answer = proxied
        .fleet
        .send(
            "GET",
            "/api/account",
            &[(HEADER, &token), ("x-forwarded-for", "192.0.2.7")],
            Bytes::new(),
        )
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    assert!(answer.header("set-cookie").is_none());
    assert!(answer.json().get("profile").is_none(), "{}", answer.text());
}
