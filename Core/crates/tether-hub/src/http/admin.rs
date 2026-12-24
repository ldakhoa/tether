//! `/api/v1/admin/…`: what an administrator does without the fleet page (see
//! [`crate::administration`]), for an administrator token or an administrator signed in on the
//! page. Every other token is refused.
//!
//! An administrator token is taken only where nobody on the way can read it: over HTTPS, or from
//! the hub's own computer. A proxy in front has to say that it was reached over HTTPS. With a token
//! in the request a cookie beside it counts for nothing, so that a token is never more than it is
//! on its own.

use super::*;
use crate::accounts::administrator;
use crate::administration::{self, Action, By, admit};

const NO_TOKEN: &str = "This needs an administrator token that works now: it may have ended or been revoked, its owner may be no administrator any more, or administrator tokens are off on this hub.";
pub(super) const UNPROTECTED: &str = "Administrator tokens are taken over HTTPS only, or from the hub's own computer. Revoke this one if it crossed a network, and make another.";

/// The same behind a proxy that leaves it open whether the client used HTTPS.
pub(super) const UNSAID: &str = "Administrator tokens are taken over HTTPS only, and the proxy in front of this hub does not say how it was reached: it has to send one header X-Forwarded-Proto with the value https. Revoke this token if it crossed a network without HTTPS, and make another.";

/// The administrator token a request carries, with what it may do now. None when it carries no
/// token at all. `protected` has the refusal if someone on the way could have read it.
pub(super) fn by_token(
    shared: &Shared,
    headers: &HeaderMap,
    protected: Result<(), &'static str>,
) -> Option<Result<By, Response<Body>>> {
    if !headers.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let Some(hash) = bearer(headers).and_then(administrator::hash_of) else {
        return Some(Err(error(shared, StatusCode::UNAUTHORIZED, NO_TOKEN)));
    };
    if let Err(sentence) = protected {
        return Some(Err(error(shared, StatusCode::FORBIDDEN, sentence)));
    }
    if headers.contains_key(header::ORIGIN) && !same_origin(shared, headers) {
        let sentence = "A page of another site cannot use an administrator token.";
        return Some(Err(error(shared, StatusCode::FORBIDDEN, sentence)));
    }
    shared.refresh();
    let id = (shared.fleet().team.admin_token(&hash))
        .filter(|_| shared.limits().admin_tokens)
        .map(str::to_owned);
    Some(match id {
        Some(id) => Ok(By::Token { hash, id }),
        None => Err(error(shared, StatusCode::UNAUTHORIZED, NO_TOKEN)),
    })
}

/// Answers one request below `/api/v1/admin/`. `path` is what follows.
pub(super) async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    path: &str,
    protected: Result<(), &'static str>,
    sender: proxy::Sender,
) -> Response<Body> {
    let headers = request.headers();
    let by = match by_token(&shared, headers, protected) {
        Some(Ok(by)) => by,
        Some(Err(refused)) => return refused,
        None => {
            if request.method() != Method::GET && !same_origin(&shared, headers) {
                let path = request.uri().path();
                return refusals::origin(&shared, headers, sender, path, false);
            }
            match member(&shared, headers) {
                Some(member) => By::Person(member),
                None => return not_member(&shared),
            }
        }
    };
    if !matches!(
        *request.method(),
        Method::GET | Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        return error(
            &shared,
            StatusCode::METHOD_NOT_ALLOWED,
            "Use GET, POST, PUT, PATCH or DELETE.",
        );
    }
    let action = Action::parse(request.method(), path).filter(|action| !action.only_here());
    let Some(action) = action else {
        return error(&shared, StatusCode::NOT_FOUND, "Nothing here.");
    };
    let answered = |(status, value): administration::Answer| json_response(&shared, status, value);
    if let Err(refused) = admit(&shared, &by, &action) {
        return answered(refused);
    }
    match action {
        // Both have queries of their own.
        Action::Follow => {
            let listener = operations::stream::Listener::Administrator(by);
            return operations::stream::follow(shared, listener, &request).await;
        }
        Action::Logs => return logs(&shared, &by, &request),
        _ => {}
    }
    let text = match administration::in_words(request.uri().query()) {
        Ok(text) => text,
        Err(refused) => return answered(refused),
    };
    let body = if action.takes_body() {
        if let Some(refused) = not_json(&shared, &request) {
            return refused;
        }
        read_json_limit(request, administration::MAX_BODY).await
    } else {
        None
    };
    // Asks again whether they may: the body may have taken its time.
    answered(administration::run(&shared, &by, action, text, body).await)
}

/// The newest lines of the hub's log that may leave its computer (see [`crate::recent_log`]).
fn logs(shared: &Shared, by: &By, request: &Request<Incoming>) -> Response<Body> {
    use crate::recent_log::{RECENT, Wanted, write};
    if let By::Person(_) = by {
        // A page never shows them, so none that got hold of a session can take them away.
        let sentence =
            "The hub's log is read with an administrator token, not from the fleet page.";
        return error(shared, StatusCode::FORBIDDEN, sentence);
    }
    let Some(pairs) = operations::query(request, &["since", "level", "limit", "format"]) else {
        return error(shared, StatusCode::BAD_REQUEST, "Check the query.");
    };
    let get = |name: &str| pairs.get(name).map(String::as_str);
    let text = match get("format") {
        None | Some("json") => false,
        Some("text") => true,
        Some(_) => {
            let sentence = "Ask for format json or text.";
            return error(shared, StatusCode::BAD_REQUEST, sentence);
        }
    };
    let wanted = match Wanted::parse(get("since"), get("level"), get("limit")) {
        Ok(wanted) => wanted,
        Err(message) => return error(shared, StatusCode::BAD_REQUEST, &message),
    };
    let mut answer = RECENT.read(&wanted);
    if text {
        let mut out = Vec::new();
        // Writing to memory does not fail.
        let _ = write(&answer, &mut out);
        answer["text"] = String::from_utf8_lossy(&out).into();
    }
    json_response(shared, StatusCode::OK, answer)
}
