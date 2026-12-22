//! A logo is visible only to signed-in members of this workspace. Uploads use
//! a separate bounded request so that the normal account JSON limit stays small.
use super::{
    Body, Shared, account_error, accounts, error, full, json_response, member, not_member, secure,
    session_cookie,
};
use http::{HeaderValue, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use image::ImageFormat;
use std::sync::Arc;
use std::time::Duration;

const MAX_LOGO: usize = 2 * 1024 * 1024;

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
    let mime = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok());
    let format = match mime {
        Some("image/png") => ImageFormat::Png,
        Some("image/jpeg") => ImageFormat::Jpeg,
        _ => {
            return error(
                shared,
                StatusCode::BAD_REQUEST,
                "Choose a PNG or JPEG logo.",
            );
        }
    };
    let Some(turn) = shared.sign_ins.member_turn(&admin.key).await else {
        return account_error(shared, accounts::Error::Busy(1));
    };
    let body = Limited::new(request.into_body(), MAX_LOGO).collect();
    let bytes = match tokio::time::timeout(Duration::from_secs(10), body).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => {
            return error(
                shared,
                StatusCode::PAYLOAD_TOO_LARGE,
                "Choose a logo up to 2 MB.",
            );
        }
        _ => {
            return error(
                shared,
                StatusCode::BAD_REQUEST,
                "The logo upload was interrupted.",
            );
        }
    };
    let worker = Arc::clone(shared);
    let changed = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let logo = accounts::Logo::from_upload(&bytes, format)?;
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
