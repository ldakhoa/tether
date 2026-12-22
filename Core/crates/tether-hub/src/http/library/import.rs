//! Import a downloadable archive through the normal build upload path.
//! The address can contain a signed query. Never store it, log it, or
//! include it (or a response from the file server) in a user-facing error.
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use futures_util::TryStreamExt;
use http::{Request, Response, StatusCode, Uri, header};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{Error, Result, Upload, check_space, header_text, invalid, receive, too_large};
use crate::public_https;

#[cfg(test)]
mod tests;

const MAX_REDIRECTS: usize = 3;
const REQUEST_TIME: Duration = Duration::from_secs(15);

fn bad_link() -> Error {
    invalid("Use a direct HTTPS link to a build on a public host.")
}

fn unavailable() -> Error {
    invalid("The hub couldn’t download the build. Check the link and its expiration.")
}

fn address(link: &str) -> Result<Uri> {
    if link.len() > 8192 || link.contains(['#', '\\']) {
        return Err(bad_link());
    }
    let uri = link.parse::<Uri>().map_err(|_| bad_link())?;
    let authority = uri.authority().ok_or_else(bad_link)?;
    let host = authority.host();
    if uri.scheme_str() != Some("https")
        || authority
            .as_str()
            .strip_suffix(":443")
            .unwrap_or(authority.as_str())
            != host
        || !public_https::domain(&host.to_ascii_lowercase())
    {
        return Err(bad_link());
    }
    if uri.path().ends_with('/') {
        return Err(invalid("Link to a file. For an .app folder, zip it first."));
    }
    if uri.path().to_ascii_lowercase().ends_with(".ipa") {
        return Err(invalid(
            "Use a ZIP containing a simulator .app. Device .ipa files won’t work.",
        ));
    }
    Ok(uri)
}

// Only the archive type matters to prepare(). A URL ending in .app, .zip
// or a signed download endpoint must serve a ZIP with one .app at its root.
fn archive_name(uri: &Uri) -> &'static str {
    let path = uri.path().to_ascii_lowercase();
    if path.ends_with(".apk") {
        "build.apk"
    } else if path.ends_with(".tgz") || path.ends_with(".tar.gz") {
        "build.tgz"
    } else {
        "build.app.zip"
    }
}

fn redirect(uri: &Uri, next: &str) -> Result<Uri> {
    if next.starts_with('/') && !next.starts_with("//") {
        address(&format!(
            "https://{}{next}",
            uri.host().ok_or_else(bad_link)?
        ))
    } else {
        address(next)
    }
}

async fn request(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    uri: &Uri,
    tasks: &mut JoinSet<hyper::Result<()>>,
) -> Result<Response<Incoming>> {
    // Construct a fresh request, even across redirects. No hub credentials,
    // Referer, cookies or client-provided headers travel to the file host.
    let request = Request::get(uri.path_and_query().ok_or_else(bad_link)?.as_str())
        .header(header::HOST, uri.host().ok_or_else(bad_link)?)
        .header(header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|_| bad_link())?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| unavailable())?;
    tasks.spawn(connection);
    sender
        .send_request(request)
        .await
        .map_err(|_| unavailable())
}

async fn store_build(
    response: Response<Incoming>,
    name: &str,
    folder: &Path,
    limit: u64,
    keep: u64,
) -> Result<Upload> {
    if response.status() != StatusCode::OK {
        return Err(unavailable());
    }
    if header_text(response.headers(), &header::CONTENT_TYPE).is_some_and(|kind| {
        kind.split(';')
            .next()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/html"))
    }) {
        return Err(invalid(
            "That link returned a web page. Link to the ZIP file or APK directly.",
        ));
    }
    let length = header_text(response.headers(), &header::CONTENT_LENGTH)
        .and_then(|value| value.parse::<u64>().ok());
    if let Some(length) = length {
        if length > limit {
            return Err(too_large());
        }
        check_space(folder, length, keep)?;
    }
    let chunks = crate::uploads::rate_limited(
        response.into_body().into_data_stream(),
        length.unwrap_or(limit),
    )
    .map_err(|_| unavailable());
    receive(chunks, name.to_owned(), folder, limit, keep).await
}

pub(super) async fn download(link: &str, folder: &Path, limit: u64, keep: u64) -> Result<Upload> {
    let uri = address(link)?;
    let tls = public_https::connector().map_err(|_| unavailable())?;
    fetch(uri, folder, limit, keep, |host| {
        let tls = tls.clone();
        async move {
            public_https::connect(&tls, &host, false)
                .await
                .map_err(|err| match err {
                    public_https::Failure::Blocked => bad_link(),
                    public_https::Failure::Unavailable => unavailable(),
                })
        }
    })
    .await
}

async fn fetch<S, F>(
    mut uri: Uri,
    folder: &Path,
    limit: u64,
    keep: u64,
    mut connect: impl FnMut(String) -> F,
) -> Result<Upload>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Future<Output = Result<S>> + Send,
{
    let mut name = archive_name(&uri);
    for hop in 0..=MAX_REDIRECTS {
        // Dropping this set closes a partial download on cancellation, timeout
        // or redirect, including when the client loses access to the library.
        let mut tasks = JoinSet::new();
        let response = timeout(REQUEST_TIME, async {
            let host = uri.host().ok_or_else(bad_link)?.to_ascii_lowercase();
            let stream = connect(host).await?;
            request(stream, &uri, &mut tasks).await
        })
        .await
        .map_err(|_| unavailable())??;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return store_build(response, name, folder, limit, keep).await;
        }
        if hop == MAX_REDIRECTS {
            break;
        }
        let next = header_text(response.headers(), &header::LOCATION).ok_or_else(unavailable)?;
        uri = redirect(&uri, next)?;
        if name == "build.app.zip" {
            name = archive_name(&uri);
        }
    }
    Err(invalid(
        "Too many redirects. Link directly to the build file.",
    ))
}
