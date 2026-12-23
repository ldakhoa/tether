//! A person's picture: `PUT` and `DELETE /api/v1/profile/picture` for one's own, and for members
//! `GET /api/v1/people/<id>/picture/<version>` and `GET /api/v1/people/pictures`, which says who
//! has one. No token reaches them.

use super::*;

const WORDS: logo::Words = logo::Words {
    kind: "Choose a PNG or JPEG picture.",
    large: "Choose a picture up to 2 MB.",
    interrupted: "The picture upload was interrupted.",
};

/// `PUT` sets the caller's picture and `DELETE` removes it. Nobody changes another person's.
pub(super) async fn change(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    client: accounts::Client,
    sender: proxy::Sender,
) -> Response<Body> {
    if !same_origin(shared, request.headers()) {
        let path = request.uri().path();
        return refusals::origin(shared, request.headers(), sender, path, false);
    }
    let signed_in = session_cookie(shared, request.headers())
        .and_then(|cookie| Some((shared.member(&cookie)?, cookie)));
    let Some((owner, cookie)) = signed_in else {
        return not_member(shared);
    };
    if shared.fleet().team.actor(&owner.key).is_none() {
        return not_member(shared);
    }
    let upload = if request.method() == Method::DELETE {
        None
    } else {
        match logo::uploaded(shared, &owner.key, request, &WORDS).await {
            Ok(upload) => Some(upload),
            Err(refused) => return refused,
        }
    };
    let worker = Arc::clone(shared);
    let changed = tokio::task::spawn_blocking(move || {
        let (action, _turn) = match upload {
            Some(upload) => {
                let picture = accounts::Picture::from_upload(&upload.bytes, upload.format)?;
                (accounts::Action::SetPicture(picture), Some(upload.turn))
            }
            None => (accounts::Action::RemovePicture, None),
        };
        // apply checks the original cookie again, so whoever signed out during the upload
        // changes nothing.
        accounts::apply(&worker, action, Some(&cookie), false, client)
    })
    .await;
    match changed {
        Ok(Ok(accounts::Reply::Changed(result))) => json_response(shared, StatusCode::OK, result),
        Ok(Err(problem)) => account_error(shared, problem),
        _ => error(
            shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The picture was not saved.",
        ),
    }
}

/// Answers a read below `/api/v1/people/`.
pub(super) fn read(shared: &Shared, request: &Request<Incoming>) -> Response<Body> {
    let Some(reader) = member(shared, request.headers()) else {
        return not_member(shared);
    };
    let team = shared.fleet().team;
    if team.actor(&reader.key).is_none() {
        return not_member(shared);
    }
    let path = request.uri().path();
    if path == "/api/v1/people/pictures" {
        return json_response(shared, StatusCode::OK, team.person_pictures());
    }
    let Some(bytes) = team.person_picture(path) else {
        return error(shared, StatusCode::NOT_FOUND, "No such picture.");
    };
    let mut response = Response::new(full(bytes));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    // Another picture has another address. Only this person's own browser may keep it.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400, immutable"),
    );
    secure(shared, response)
}
