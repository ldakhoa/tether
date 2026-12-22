//! Requests that carry the sign-in proxy's token (see [`crate::sign_in_proxy`]).
//!
//! Before a request reaches its route, [`admit`] takes the proxy's header off it, checks the
//! token and, when it holds and its person may get in, makes sure the request goes on with a
//! session of that person's account: the cookie's own when it is theirs, a new one otherwise.
//! The routes then see an ordinary session cookie. [`finish`] gives the browser that cookie.
//!
//! - A request with a hub token in `Authorization` is judged by that token alone. Any other
//!   `Authorization` a proxy adds (`Basic`, or its own signed token as a bearer) is dropped.
//! - A `POST` that fails the same-origin check opens nothing, and neither does a request
//!   another site caused that is not a navigation (`Sec-Fetch-Site: cross-site`).
//! - `POST /api/leave` sets a mark in the browser, a second cookie that names the person who
//!   signed out. While the browser sends it, that person's tokens open no session there, until
//!   `POST /api/account/sign-in-proxy` with `sign_in` clears it.
//! - A token that does not hold changes no session; a refused person ends only a session the
//!   proxy opened.
//! - No session opens over plain HTTP, except on loopback.

use serde::Deserialize;

use super::*;
use crate::accounts::sign_in_proxy::{self as accounts_proxy, Decision, Refusal};
use crate::fleet::now;
use crate::sign_in_proxy::token::{self, Identity, LEEWAY, Reason};

/// The route for linking, unlinking and signing in again.
pub(super) const PATH: &str = "/api/account/sign-in-proxy";
/// The longest `path` the sign-in address is given.
const MAX_RETURN_PATH: usize = 512;

/// What the proxy's token did for one request, for its route and its answer.
#[derive(Clone, Default)]
pub(super) struct Admission {
    /// Why the token opened no session.
    reason: Option<Reason>,
    /// The token's person, when the token holds.
    identity: Option<Identity>,
    /// The cookie to give the browser, and for how many seconds.
    set_cookie: Option<(String, u64)>,
    /// The browser's session ended: clear its cookie.
    clear_cookie: bool,
    /// The signed-out mark to set, or to clear (None).
    mark: Option<Option<String>>,
}

impl Admission {
    fn refused(reason: Reason) -> Self {
        Self {
            reason: Some(reason),
            ..Self::default()
        }
    }
}

/// Puts `cookie` in the request's Cookie header in place of the session cookie it had.
fn use_cookie<B>(shared: &Shared, request: &mut Request<B>, cookie: Option<&str>) {
    let name = shared.policy.cookie_name();
    let mut pairs: Vec<String> = request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .map(str::trim)
        .filter(|pair| !pair.is_empty() && pair.split_once('=').is_none_or(|(key, _)| key != name))
        .map(str::to_owned)
        .collect();
    if let Some(cookie) = cookie {
        pairs.push(format!("{name}={cookie}"));
    }
    let headers = request.headers_mut();
    headers.remove(header::COOKIE);
    if !pairs.is_empty()
        && let Ok(value) = HeaderValue::from_str(&pairs.join("; "))
    {
        headers.insert(header::COOKIE, value);
    }
}

/// Takes the proxy's token off `request`: the value of its header, or of `Authorization` when
/// that is the header and the value is a bearer shaped like a signed token. `Err` for a header
/// that is there twice or is not text. None when the request has no token for the hub to read.
fn take_token<B>(
    request: &mut Request<B>,
    rules: &crate::sign_in_proxy::config::Rules,
) -> Option<Result<String, Reason>> {
    let headers = request.headers_mut();
    if rules.header_is_authorization() {
        let token = bearer(headers)
            .filter(|value| token::looks_signed(value))?
            .to_owned();
        headers.remove(header::AUTHORIZATION);
        return Some(Ok(token));
    }
    let values: Vec<HeaderValue> = headers.get_all(&rules.header).iter().cloned().collect();
    headers.remove(&rules.header);
    if values.is_empty() {
        return None;
    }
    // A bearer that is not shaped like a signed token is a Tether token: the request is judged
    // by it alone. Anything else in Authorization is the proxy's own and is dropped.
    let hub_token = headers.get_all(header::AUTHORIZATION).iter().any(|value| {
        value
            .to_str()
            .ok()
            .and_then(|value| value.split_once(' '))
            .is_some_and(|(scheme, token)| {
                scheme.eq_ignore_ascii_case("bearer") && !token::looks_signed(token.trim())
            })
    });
    if hub_token {
        return None;
    }
    headers.remove(header::AUTHORIZATION);
    Some(match values.as_slice() {
        [one] => one
            .to_str()
            .map(|text| text.trim().to_owned())
            .map_err(|_| Reason::Malformed),
        _ => Err(Reason::Malformed),
    })
}

/// Whether a session may open for this request: over HTTPS, or for a client that connects on
/// loopback itself. A trusted proxy on loopback does not count: its client may be anywhere, and
/// may have reached it over plain HTTP.
fn transport_allows<B>(shared: &Shared, request: &Request<B>, peer: &proxy::Peer<'_>) -> bool {
    shared.policy.secure_cookies()
        || (peer.direct_loopback()
            && header_text(request.headers(), &header::HOST)
                .and_then(crate::origin::authority)
                .is_some_and(|(name, _)| crate::origin::is_loopback_name(&name)))
}

/// Reads the proxy's token on `request`, before its route. None when the hub has no sign-in
/// proxy or the request carries no token.
pub(super) async fn admit(
    shared: &Arc<Shared>,
    request: &mut Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Option<Admission> {
    let active = shared.sign_in_proxy.active()?;
    let asks_again = request.method() == Method::POST
        && request.uri().path() == PATH
        && same_origin(shared, request.headers());
    let mut admission = match take_token(request, &active.rules) {
        Some(taken) => decide(shared, &active, request, peer, taken).await,
        None if asks_again => Admission::default(),
        None => return None,
    };
    if asks_again {
        // Cleared also without a usable token: the page clears it, then opens the sign-in
        // address, and the session opens on the way back.
        admission.mark = Some(None);
    }
    request.extensions_mut().insert(admission.clone());
    Some(admission)
}

/// The signed-out mark's cookie name: `__Host-` with `Secure`, like the session cookie.
fn mark_name(shared: &Shared) -> &'static str {
    if shared.policy.secure_cookies() {
        "__Host-tether-hub-signed-out"
    } else {
        "tether-hub-signed-out"
    }
}

/// Whether the browser sent the signed-out mark `mark`.
fn marked<B>(shared: &Shared, request: &Request<B>, mark: &str) -> bool {
    let name = mark_name(shared);
    request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .any(|(key, value)| key == name && value == mark)
}

fn mark_cookie(shared: &Shared, mark: Option<&str>) -> HeaderValue {
    let secure = if shared.policy.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    // Lax, not Strict: a link from another site must not sign the person in again either.
    HeaderValue::from_str(&format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
        mark_name(shared),
        mark.unwrap_or_default(),
        if mark.is_some() {
            crate::accounts::LIFETIME.as_secs()
        } else {
            0
        }
    ))
    .expect("marks are ASCII")
}

/// A request another site caused that does not open a page of its own: a script, an image, a
/// frame, a form a page posts in the background. The proxy signs those in too, which the session
/// cookie's `SameSite=Strict` would not. A frame navigates as well, so its destination counts:
/// frames nobody sees could otherwise open session after session and push the person's own out.
fn caused_elsewhere<B>(request: &Request<B>) -> bool {
    let is = |name: &'static str, wanted: &str| {
        header_text(request.headers(), &HeaderName::from_static(name))
            .is_some_and(|value| value.eq_ignore_ascii_case(wanted))
    };
    is("sec-fetch-site", "cross-site")
        && !(is("sec-fetch-mode", "navigate") && is("sec-fetch-dest", "document"))
}

async fn decide(
    shared: &Arc<Shared>,
    active: &crate::sign_in_proxy::Active,
    request: &mut Request<Incoming>,
    peer: &proxy::Peer<'_>,
    taken: Result<String, Reason>,
) -> Admission {
    let proxy = &shared.sign_in_proxy;
    let token = match taken {
        Ok(token) => token,
        Err(reason) => return Admission::refused(reason),
    };
    let method = request.method().clone();
    let path = request.uri().path();
    if caused_elsewhere(request)
        || (!matches!(method, Method::GET | Method::HEAD)
            && !same_origin(shared, request.headers()))
    {
        return Admission::default();
    }
    if method == Method::POST && path == "/api/leave" {
        // The claims are read without checking the token: the mark can only keep the person it
        // names from being signed in again in this browser.
        let parsed = token::parse(&token);
        let claimed = parsed.as_ref().ok().and_then(|parsed| parsed.claimed());
        return Admission {
            mark: claimed.map(|(issuer, subject)| {
                Some(crate::sign_in_proxy::signed_out_mark(issuer, subject))
            }),
            ..Admission::default()
        };
    }
    let asks_again = method == Method::POST && path == PATH;
    let cookie = session_cookie(shared, request.headers());
    let current = cookie
        .as_deref()
        .and_then(|cookie| shared.session_of(cookie));
    let identity = match proxy.verify(active, &token, current.is_none()).await {
        Ok(identity) => identity,
        Err(reason) => {
            proxy.say(reason.as_str(), || {
                format!(
                    "refused a sign-in through the proxy ({}): {}",
                    reason.as_str(),
                    reason.sentence()
                )
            });
            return Admission::refused(reason);
        }
    };
    if !asks_again
        && marked(
            shared,
            request,
            &crate::sign_in_proxy::signed_out_mark(&identity.issuer, &identity.subject),
        )
    {
        return Admission {
            identity: Some(identity),
            ..Admission::default()
        };
    }
    let mut admission = Admission {
        identity: Some(identity.clone()),
        ..Admission::default()
    };
    // Ends the browser's session when it was the proxy's, for a refused person.
    let refuse = |mut admission: Admission, reason: Reason| {
        if let (Some(cookie), Some(session)) = (cookie.as_deref(), &current)
            && session.proxy.is_some()
        {
            shared.leave(cookie);
            admission.clear_cookie = true;
        }
        admission.reason = Some(reason);
        admission
    };
    let key = match shared.with_team(|team| team.decide(&active.rules, &identity, now())) {
        Decision::Existing(key) => key,
        Decision::Refused(reason) => {
            proxy.say(reason.as_str(), || {
                format!(
                    "refused a sign-in through the proxy for {} ({}): {}",
                    identity.email,
                    reason.as_str(),
                    reason.sentence()
                )
            });
            return refuse(admission, reason);
        }
        _ if active.damaged => {
            proxy.say("damaged", || {
                "sign-in-proxy.json is damaged: nobody new joins through the proxy until it is fixed".to_owned()
            });
            return admission;
        }
        _ => {
            let state = shared.state.clone();
            let rules = active.rules.clone();
            let person = identity.clone();
            let made = tokio::task::spawn_blocking(move || {
                accounts_proxy::sign_in(&state, &rules, &person)
            })
            .await;
            shared.refresh();
            match made {
                Ok(Ok(key)) => {
                    crate::log(&format!(
                        "{} signed in through the proxy for the first time",
                        identity.email
                    ));
                    key
                }
                Ok(Err(Refusal::Reason(reason))) => return refuse(admission, reason),
                Ok(Err(Refusal::Store(cause))) => {
                    proxy.say("store", || {
                        format!("could not save a first sign-in through the proxy: {cause}")
                    });
                    return admission;
                }
                Err(cause) => {
                    proxy.say("store", || {
                        format!("a first sign-in through the proxy stopped: {cause}")
                    });
                    return admission;
                }
            }
        }
    };
    let person = accounts_proxy::identity_hash(&identity.issuer, &identity.subject);
    let time = now();
    let until = identity
        .expires
        .saturating_add(LEEWAY)
        .min(time + crate::accounts::LIFETIME.as_secs() as i64);
    match (cookie.as_deref(), &current) {
        // A session the proxy opened for another identity of this account is not this person's:
        // that identity may be unlinked by now.
        (Some(cookie), Some(session))
            if session.key == key
                && session
                    .proxy
                    .as_ref()
                    .is_none_or(|own| own.identity == person) =>
        {
            if session.proxy.is_some()
                && let Some(until) = shared.extend_proxy_session(cookie, until)
            {
                admission.set_cookie = Some((cookie.to_owned(), (until - time).max(0) as u64));
            }
            return admission;
        }
        (Some(cookie), Some(_)) => {
            // The proxy says someone else is here now.
            shared.leave(cookie);
            use_cookie(shared, request, None);
            admission.clear_cookie = true;
        }
        _ => {}
    }
    if active.damaged {
        return admission;
    }
    if !transport_allows(shared, request, peer) {
        proxy.say("transport", || {
            "opened no session through the proxy over plain HTTP: set an https public origin; without one only a browser that connects on loopback itself is signed in, not one behind a trusted proxy".to_owned()
        });
        return admission;
    }
    let (cookie, until) = proxy.session_for(
        &token,
        |cookie| {
            shared
                .session_of(cookie)
                .is_some_and(|session| session.key == key)
        },
        || (shared.open_proxy_session(key.clone(), person, until), until),
    );
    use_cookie(shared, request, Some(&cookie));
    admission.set_cookie = Some((cookie, (until - time).max(0) as u64));
    admission.clear_cookie = false;
    admission
}

/// Gives the browser the session [`admit`] chose, unless the route set a cookie itself.
pub(super) fn finish(
    shared: &Shared,
    admission: Option<Admission>,
    mut response: Response<Body>,
) -> Response<Body> {
    let Some(admission) = admission else {
        return response;
    };
    let own = format!("{}=", shared.policy.cookie_name());
    let route_set = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .any(|value| value.to_str().is_ok_and(|value| value.starts_with(&own)));
    let session = match (admission.set_cookie, admission.clear_cookie) {
        _ if route_set => None,
        (Some((cookie, seconds)), _) => Some(session_set_cookie(shared, &cookie, seconds)),
        (None, true) => Some(session_set_cookie(shared, "", 0)),
        (None, false) => None,
    };
    let mark = admission
        .mark
        .map(|mark| mark_cookie(shared, mark.as_deref()));
    if session.is_none() && mark.is_none() {
        return response;
    }
    let headers = response.headers_mut();
    for cookie in session.into_iter().chain(mark) {
        headers.append(header::SET_COOKIE, cookie);
    }
    // The page's files are `no-cache`, which a shared cache may still keep, cookie and all.
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The return path a sign-in address gets: a path on this hub, from `?path=`, else `/`.
fn return_path(query: Option<&str>) -> String {
    let path = query
        .into_iter()
        .flat_map(|query| form_urlencoded::parse(query.as_bytes()))
        .find(|(name, _)| name == "path")
        .map(|(_, value)| value.into_owned())
        .filter(|path| {
            path.starts_with('/')
                && !path.starts_with("//")
                && !path.starts_with("/\\")
                && path.len() <= MAX_RETURN_PATH
                && !path.chars().any(char::is_control)
        })
        .unwrap_or_else(|| "/".to_owned());
    form_urlencoded::byte_serialize(path.as_bytes()).collect()
}

/// The person the proxy's token on `request` names, when the token holds.
pub(super) fn identity<B>(request: &Request<B>) -> Option<Identity> {
    request.extensions().get::<Admission>()?.identity.clone()
}

/// Adds what the page needs about the sign-in proxy to `GET /api/account`'s answer `value`:
/// signed in, whether the proxy opened the session, which sign-ins are linked to the person's own
/// account and where signing out goes on; signed out, where to sign in. With a refused token, why.
pub(super) fn account_fields(
    shared: &Shared,
    request: &Request<Incoming>,
    value: &mut serde_json::Value,
) {
    let Some(active) = shared.sign_in_proxy.active() else {
        return;
    };
    let admission = request.extensions().get::<Admission>();
    if value.get("profile").is_some() {
        let session =
            session_cookie(shared, request.headers()).and_then(|cookie| shared.session_of(&cookie));
        if let Some(session) = &session {
            value["linkedSignIns"] =
                json!(shared.with_team(|team| team.own_sign_ins(&session.key)));
        }
        let session = session.filter(|session| session.proxy.is_some());
        value["proxySession"] = json!(session.is_some());
        if let Some(session) = session {
            // The page asks again before then, with the proxy's newer token, to keep its
            // connections open.
            value["sessionEndsIn"] = json!((session.ends - now()).max(0));
        }
        if let Some(url) = &active.rules.sign_out_url {
            value["signOutUrl"] = json!(url);
        }
    } else if let Some(url) = &active.rules.sign_in_url {
        value["signInUrl"] = json!(url.replace("{path}", &return_path(request.uri().query())));
    }
    if let Some(reason) = admission.and_then(|admission| admission.reason) {
        value["reason"] = json!(reason.as_str());
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    action: String,
    #[serde(default)]
    password: Option<String>,
}

/// `POST /api/account/sign-in-proxy`: `{"action": "sign_in"}` signs in again after leaving;
/// `{"action": "link" | "unlink", "password"}` links the proxy's sign-in of this request to the
/// signed-in account, or unlinks the account's sign-ins from this proxy.
pub(super) async fn change(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    let Some(active) = shared.sign_in_proxy.active() else {
        return error(
            shared,
            StatusCode::NOT_FOUND,
            "This hub has no sign-in proxy.",
        );
    };
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    let client = peer.client(request.headers());
    let admission = request
        .extensions()
        .get::<Admission>()
        .cloned()
        .unwrap_or_default();
    let cookie = session_cookie(shared, request.headers());
    let Some(change) = read_typed_json::<Change>(request, MAX_API_BODY).await else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Check the fields and try again.",
        );
    };
    let refused = |reason: Reason| {
        json_response(
            shared,
            StatusCode::FORBIDDEN,
            json!({
                "error": reason.sentence(), "reason": reason.as_str(), "code": reason.as_str(),
            }),
        )
    };
    if change.action == "sign_in" {
        // The mark is cleared in any case (see `admit`); a session opens when the token holds.
        let kept = admission.identity.is_some()
            && admission.reason.is_none()
            && cookie
                .as_deref()
                .and_then(|cookie| shared.session_of(cookie))
                .is_some();
        let mut value = json!({ "signedIn": admission.set_cookie.is_some() || kept });
        if let Some(reason) = admission.reason {
            value["reason"] = json!(reason.as_str());
        }
        return json_response(shared, StatusCode::OK, value);
    }
    let linking = match change.action.as_str() {
        "link" => true,
        "unlink" => false,
        _ => {
            return error(
                shared,
                StatusCode::BAD_REQUEST,
                "Check the fields and try again.",
            );
        }
    };
    let Some(member) = cookie.as_deref().and_then(|cookie| shared.member(cookie)) else {
        return account_error(shared, accounts::Error::SignedOut);
    };
    let Some(password) = change.password else {
        return error(
            shared,
            StatusCode::BAD_REQUEST,
            "Give your password to change this.",
        );
    };
    if linking && admission.reason == Some(Reason::Removed) {
        // Someone's password must not let a person back in who was removed from the team.
        return refused(Reason::Removed);
    }
    let identity = match (linking, admission.identity) {
        (true, None) => {
            return match admission.reason {
                Some(reason) => refused(reason),
                None => error(
                    shared,
                    StatusCode::BAD_REQUEST,
                    "The sign-in proxy sent no sign-in with this request. Open the hub through it.",
                ),
            };
        }
        (_, identity) => identity,
    };
    let Some(turn) = shared.sign_ins.member_turn(&member.key).await else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    let worker = shared.clone();
    let issuer = active.rules.issuer.clone();
    let key = member.key.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        match identity.filter(|_| linking) {
            Some(identity) => accounts_proxy::link_own(&worker, &key, &password, &identity, client)
                .map(|linked| json!({ "linked": linked })),
            None => accounts_proxy::unlink_own(&worker, &key, &password, &issuer, client)
                .map(|removed| json!({ "unlinked": removed })),
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => {
            crate::log(&format!(
                "{} {} their sign-in through the proxy",
                member.name,
                if linking { "linked" } else { "unlinked" }
            ));
            json_response(shared, StatusCode::OK, value)
        }
        Ok(Err(failure)) => account_error(shared, failure),
        Err(failure) => caused(
            error(
                shared,
                StatusCode::INTERNAL_SERVER_ERROR,
                "The hub could not make this change.",
            ),
            format!("the sign-in proxy change stopped: {failure}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sign_in_address_returns_only_to_a_path_on_this_hub() {
        assert_eq!(
            return_path(Some("path=%2Fh%2Fmac%2F%3Fx%3D1")),
            "%2Fh%2Fmac%2F%3Fx%3D1"
        );
        for outside in [
            None,
            Some("path=https%3A%2F%2Fexample.com%2F"),
            Some("path=%2F%2Fexample.com"),
            Some("path=%2F%5Cexample.com"),
            Some("path=relative"),
            Some("path=%2F%0Aheader"),
        ] {
            assert_eq!(return_path(outside), "%2F", "{outside:?}");
        }
        let long = format!("path=/{}", "a".repeat(MAX_RETURN_PATH));
        assert_eq!(return_path(Some(&long)), "%2F");
    }
}
