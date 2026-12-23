//! A logo is visible only to signed-in members of this workspace. Uploads use
//! a separate bounded request so that the normal account JSON limit stays small.
use super::{
    Body, Shared, account_error, accounts, error, full, json_response, member, not_member, secure,
    session_cookie,
};
use bytes::Bytes;
use http::{HeaderValue, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use image::ImageFormat;
use std::sync::Arc;
use std::time::Duration;

const MAX_IMAGE: usize = 2 * 1024 * 1024;

pub(super) fn read(shared: &Shared, request: &Request<Incoming>) -> Response<Body> {
    let Some(reader) = member(shared, request.headers()) else {
        return not_member(shared);
    };
    let team = shared.fleet().team;
    if team.actor(&reader.key).is_none() {
        return not_member(shared);
    }
    let Some(bytes) = team
        .logo()
        .and_then(|logo| logo.picture(request.uri().path()))
    else {
        return error(shared, StatusCode::NOT_FOUND, "No such workspace logo.");
    };
    let mut response = Response::new(full(bytes));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    secure(shared, response)
}

/// What the sender of an image is told when it cannot be taken.
pub(super) struct Words {
    pub kind: &'static str,
    pub large: &'static str,
    pub interrupted: &'static str,
}

const WORDS: Words = Words {
    kind: "Choose a PNG or JPEG logo.",
    large: "Choose a logo up to 2 MB.",
    interrupted: "The logo upload was interrupted.",
};

/// An image as it was sent, not looked into yet.
pub(super) struct Upload {
    /// The sender's turn, to keep until the image is prepared.
    pub turn: accounts::Turn,
    pub bytes: Bytes,
    pub format: ImageFormat,
}

/// Receives a PNG or JPEG from the person with `key`, who sends one at a time.
pub(super) async fn uploaded(
    shared: &Shared,
    key: &str,
    request: Request<Incoming>,
    words: &Words,
) -> Result<Upload, Response<Body>> {
    let mime = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok());
    let format = match mime {
        Some("image/png") => ImageFormat::Png,
        Some("image/jpeg") => ImageFormat::Jpeg,
        _ => return Err(error(shared, StatusCode::BAD_REQUEST, words.kind)),
    };
    let Some(turn) = shared.sign_ins.member_turn(key).await else {
        return Err(account_error(shared, accounts::Error::Busy(1)));
    };
    let body = Limited::new(request.into_body(), MAX_IMAGE).collect();
    match tokio::time::timeout(Duration::from_secs(10), body).await {
        Ok(Ok(body)) => Ok(Upload {
            turn,
            bytes: body.to_bytes(),
            format,
        }),
        Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => {
            Err(error(shared, StatusCode::PAYLOAD_TOO_LARGE, words.large))
        }
        _ => Err(error(shared, StatusCode::BAD_REQUEST, words.interrupted)),
    }
}

pub(super) async fn upload(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    client: accounts::Client,
) -> Response<Body> {
    let Some(cookie) = session_cookie(shared, request.headers()) else {
        return not_member(shared);
    };
    let Some(admin) = shared.member(&cookie) else {
        return not_member(shared);
    };
    if !shared
        .fleet()
        .team
        .administrator_keys()
        .any(|key| key == admin.key)
    {
        return account_error(shared, accounts::Error::Forbidden);
    }
    let upload = match uploaded(shared, &admin.key, request, &WORDS).await {
        Ok(upload) => upload,
        Err(refused) => return refused,
    };
    let worker = Arc::clone(shared);
    let changed = tokio::task::spawn_blocking(move || {
        let _turn = upload.turn;
        let logo = accounts::Logo::from_upload(&upload.bytes, upload.format)?;
        // apply checks the original cookie again and the state transaction
        // verifies that this member is still a workspace administrator.
        accounts::apply(
            &worker,
            accounts::Action::SetLogo(logo),
            Some(&cookie),
            false,
            client,
        )
    })
    .await;
    match changed {
        Ok(Ok(accounts::Reply::Changed(result))) => json_response(shared, StatusCode::OK, result),
        Ok(Err(problem)) => account_error(shared, problem),
        _ => error(
            shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The workspace logo was not saved.",
        ),
    }
}
