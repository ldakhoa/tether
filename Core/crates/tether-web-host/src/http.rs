//! The web server: the page's files, its `config.json`, movies on their way to the browser, and
//! the WebSocket at `/ws`. Who may ask for what is the same as on a Mac (`WebClientServer.swift`).
use std::convert::Infallible;
use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::TryStreamExt;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::json;
use tether_remote::VersionRange;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_util::io::ReaderStream;

use crate::access::Authority;
use crate::{Server, client, downloads};

/// Files and sockets open at once. A page loads about twenty files and keeps one socket.
const MAX_CONNECTIONS: usize = 128;
const HEADER_TIME: Duration = Duration::from_secs(10);
const MAX_HEADER: usize = 16 * 1024;
/// The largest message a page sends is a piece of an upload.
const MAX_MESSAGE: usize = 1024 * 1024;
/// How long browsers get to take the goodbye when the server stops.
const GOODBYE: Duration = Duration::from_millis(500);

type Body = UnsyncBoxBody<Bytes, std::io::Error>;
type Reply = Response<Body>;

fn full(bytes: impl Into<Bytes>) -> Body {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub(crate) async fn listen(server: Arc<Server>, listener: TcpListener) {
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    loop {
        let stream = tokio::select! {
            () = server.stop.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                // Out of file descriptors, most likely: others have to close first.
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        while connections.try_join_next().is_some() {}
        if let Ok(place) = places.clone().try_acquire_owned() {
            connections.spawn(serve(server.clone(), stream, Arc::new(place)));
        }
    }
    let _ = tokio::time::timeout(GOODBYE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
}

async fn serve(server: Arc<Server>, stream: TcpStream, place: Arc<OwnedSemaphorePermit>) {
    let _ = stream.set_nodelay(true);
    let (upgraded, socket) = tokio::sync::oneshot::channel();
    let upgraded = std::sync::Mutex::new(Some(upgraded));
    let service = service_fn(|mut request: Request<Incoming>| {
        let server = server.clone();
        let upgrade = hyper::upgrade::on(&mut request);
        let upgraded = &upgraded;
        async move {
            let reply = answer(&server, &request).await;
            if reply.status() == StatusCode::SWITCHING_PROTOCOLS
                && let Some(upgraded) = crate::lock(upgraded).take()
            {
                let _ = upgraded.send(upgrade);
            }
            Ok::<_, Infallible>(reply)
        }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIME)
        .max_buf_size(MAX_HEADER)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::select! {
        _ = connection => {}
        () = server.stop.cancelled() => return,
    }
    drop(crate::lock(&upgraded).take());
    if let Ok(upgrade) = socket.await
        && let Ok(stream) = upgrade.await
    {
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let socket =
            WebSocketStream::from_raw_socket(TokioIo::new(stream), Role::Server, Some(config))
                .await;
        client::serve(server, socket).await;
    }
    drop(place);
}

async fn answer(server: &Arc<Server>, request: &Request<Incoming>) -> Reply {
    let headers = request.headers();
    let Some(header) = single(headers, &header::HOST) else {
        return refusal(server, None, StatusCode::BAD_REQUEST);
    };
    let Some(host) = server.access.host(header) else {
        return refusal(server, None, StatusCode::FORBIDDEN);
    };
    let mut reply = if request.uri().path() == "/ws" {
        socket(server, request, &host)
    } else {
        page(server, request).await
    };
    secure(server, Some(&host), reply.headers_mut());
    reply
}

fn socket(server: &Server, request: &Request<Incoming>, host: &Authority) -> Reply {
    let headers = request.headers();
    if request.method() != Method::GET {
        return with(StatusCode::METHOD_NOT_ALLOWED, header::ALLOW, "GET");
    }
    let wants = |name: HeaderName, word: &str| {
        headers
            .get_all(name)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .any(|value| value.trim().eq_ignore_ascii_case(word))
    };
    if !wants(header::UPGRADE, "websocket") {
        return with(StatusCode::UPGRADE_REQUIRED, header::UPGRADE, "websocket");
    }
    if !single(headers, &header::ORIGIN).is_some_and(|origin| server.access.same_page(origin, host))
    {
        return status(StatusCode::FORBIDDEN);
    }
    let (Some("13"), Some(key)) = (
        single(headers, &header::SEC_WEBSOCKET_VERSION),
        single(headers, &header::SEC_WEBSOCKET_KEY),
    ) else {
        return status(StatusCode::BAD_REQUEST);
    };
    let mut reply = Response::new(full(""));
    *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = reply.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(accept) = HeaderValue::from_str(&derive_accept_key(key.as_bytes())) {
        headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    }
    reply
}

async fn page(server: &Arc<Server>, request: &Request<Incoming>) -> Reply {
    if ![Method::GET, Method::HEAD].contains(request.method()) {
        return with(StatusCode::METHOD_NOT_ALLOWED, header::ALLOW, "GET, HEAD");
    }
    let path = request.uri().path();
    if let Some(name) = path.strip_prefix(downloads::PREFIX) {
        // Asking only whether it is there would use the name up.
        if request.method() != Method::GET {
            return with(StatusCode::METHOD_NOT_ALLOWED, header::ALLOW, "GET");
        }
        let reply = match server.downloads.claim(name) {
            Some(file) => movie(&file).await,
            None => None,
        };
        return reply.unwrap_or_else(|| status(StatusCode::NOT_FOUND));
    }
    let mut reply = if path == "/config.json" {
        let versions = VersionRange::CURRENT;
        let config = json!({
            "hostId": server.access.host_id,
            "hostName": server.options.host_name,
            "versions": {"min": versions.min, "max": versions.max},
        });
        let mut reply = with(StatusCode::OK, header::CONTENT_TYPE, "application/json");
        *reply.body_mut() = full(config.to_string());
        reply
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        reply
    } else {
        let server = server.clone();
        let path = path.to_owned();
        let encodings = encodings(request.headers());
        tokio::task::spawn_blocking(move || {
            let root = server.options.root.as_deref();
            root.and_then(|root| file(root, &path, &encodings))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| status(StatusCode::NOT_FOUND))
    };
    if request.method() == Method::HEAD {
        *reply.body_mut() = full("");
    }
    reply
}

/// A movie, read as the browser takes it.
async fn movie(path: &Path) -> Option<Reply> {
    let file = tokio::fs::File::open(path).await.ok()?;
    let length = file.metadata().await.ok()?.len();
    let pieces = ReaderStream::with_capacity(file, 256 * 1024).map_ok(Frame::data);
    let mut reply = with(StatusCode::OK, header::CONTENT_TYPE, "video/mp4");
    *reply.body_mut() = StreamBody::new(pieces).boxed_unsync();
    let name: String = path
        .file_name()?
        .to_string_lossy()
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' => c,
            _ => '_',
        })
        .collect();
    let headers = reply.headers_mut();
    headers.insert(header::CONTENT_LENGTH, length.into());
    let disposition = format!("attachment; filename=\"{name}\"");
    headers.insert(header::CONTENT_DISPOSITION, disposition.parse().ok()?);
    Some(reply)
}

/// The codings the browser takes, as `Accept-Encoding` lists them.
fn encodings(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|item| {
            let mut parts = item.split(';').map(|part| part.trim().to_ascii_lowercase());
            let name = parts.next().filter(|name| !name.is_empty())?;
            let refused = parts.any(|part| {
                part.strip_prefix("q=")
                    .and_then(|weight| weight.parse::<f64>().ok())
                    .is_some_and(|weight| weight <= 0.0)
            });
            (!refused).then_some(name)
        })
        .collect()
}

/// A file of the page, compressed when the browser takes it and the build made such a copy.
/// Hidden files, folders and whatever a link leads to outside the page are not there.
fn file(root: &Path, path: &str, encodings: &[String]) -> Option<Reply> {
    let name = match path.strip_prefix('/')? {
        "" => "index.html",
        name => name,
    };
    let relative = Path::new(name);
    let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && !name.ends_with('/')
        && !name.contains("//")
        && relative.components().all(|part| {
            matches!(part, Component::Normal(part) if !part.as_encoded_bytes().starts_with(b"."))
        });
    if !plain {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let read = |name: &str| {
        let file = root.join(name).canonicalize().ok()?;
        (file.starts_with(&root) && file.is_file())
            .then(|| std::fs::read(file).ok())
            .flatten()
    };
    let compressed = [("br", "br"), ("gzip", "gz")]
        .into_iter()
        .filter(|(coding, _)| {
            encodings
                .iter()
                .any(|taken| taken == coding || taken == "*")
        })
        .find_map(|(coding, suffix)| Some((coding, read(&format!("{name}.{suffix}"))?)));
    let (coding, body) = match compressed {
        Some((coding, body)) if root.join(name).is_file() => (Some(coding), body),
        _ => (None, read(name)?),
    };
    let mut reply = with(StatusCode::OK, header::CONTENT_TYPE, content_type(relative));
    *reply.body_mut() = full(body);
    let headers = reply.headers_mut();
    headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    // The build puts a hash of its content in the name of every file there.
    let keep = if name.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(keep));
    if let Some(coding) = coding {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding));
    }
    Some(reply)
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The value of a header that has to be there exactly once.
fn single<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}

fn status(code: StatusCode) -> Reply {
    let mut reply = with(code, header::CONTENT_TYPE, "text/plain; charset=utf-8");
    *reply.body_mut() = full(format!("{}\n", code.canonical_reason().unwrap_or_default()));
    reply
}

fn with(code: StatusCode, name: HeaderName, value: &'static str) -> Reply {
    let mut reply = Response::new(full(""));
    *reply.status_mut() = code;
    reply
        .headers_mut()
        .insert(name, HeaderValue::from_static(value));
    reply
}

fn refusal(server: &Server, host: Option<&Authority>, code: StatusCode) -> Reply {
    let mut reply = status(code);
    secure(server, host, reply.headers_mut());
    reply
}

/// What every answer says: nothing from elsewhere runs in this page, and no other site may put
/// it in a frame.
fn secure(server: &Server, host: Option<&Authority>, headers: &mut HeaderMap) {
    let policy = [
        "default-src 'self'",
        "script-src 'self' 'wasm-unsafe-eval'",
        &format!("connect-src {}", server.access.sockets(host)),
        "img-src 'self' blob: data:",
        "media-src 'self' blob:",
        "style-src 'self'",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
    ]
    .join("; ");
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        headers.insert(header::CONTENT_SECURITY_POLICY, policy);
    }
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
}
