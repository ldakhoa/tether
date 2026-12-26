//! The HTTP side: `GET /health`, `POST /rpc` and `GET /artifacts/<id>`.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::answer::{Refusal, done};
use crate::commands::{Call, run};
use crate::hub::Hub;
use crate::sessions::{Caller, Sessions};

/// The version of the tool's protocol this speaks. The tool refuses to go on with another.
const PROTOCOL: u32 = 3;
const MAX_CONNECTIONS: usize = 128;
const MAX_BODY: usize = 256 * 1024;
const REQUEST_TIME: Duration = Duration::from_secs(10);

type Reply = Response<Full<Bytes>>;

#[derive(Debug)]
pub enum StartError {
    /// The address can be reached from other computers. The gateway has no TLS of its own, and
    /// callers send their tokens to it.
    NotLoopback,
    Bind(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotLoopback => write!(
                formatter,
                "The gateway listens only on this computer, because it has no HTTPS of its own. Put a proxy with HTTPS in front of it."
            ),
            Self::Bind(error) => write!(formatter, "The gateway cannot listen: {error}."),
        }
    }
}

impl std::error::Error for StartError {}

struct Shared {
    hub: Hub,
    sessions: Sessions,
    /// Tells the tool that a restarted gateway remembers nothing of before.
    instance: String,
}

/// A running gateway. Dropping it ends it.
pub struct Gateway {
    address: SocketAddr,
    tasks: [tokio::task::JoinHandle<()>; 2],
}

impl Gateway {
    /// Serves `hub` at `listen`. A device goes back when its session was quiet for `idle`.
    pub async fn start(listen: SocketAddr, hub: Hub, idle: Duration) -> Result<Self, StartError> {
        if !listen.ip().is_loopback() {
            return Err(StartError::NotLoopback);
        }
        let listener = TcpListener::bind(listen).await.map_err(StartError::Bind)?;
        let address = listener.local_addr().map_err(StartError::Bind)?;
        let shared = Arc::new(Shared {
            hub,
            sessions: Sessions::default(),
            instance: uuid::Uuid::new_v4().to_string(),
        });
        let tasks = [
            tokio::spawn(sweep(shared.clone(), idle)),
            tokio::spawn(serve(listener, shared)),
        ];
        Ok(Self { address, tasks })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Gives back the devices of sessions that went quiet.
async fn sweep(shared: Arc<Shared>, idle: Duration) {
    let pause = (idle / 4).clamp(Duration::from_millis(50), Duration::from_secs(15));
    loop {
        tokio::time::sleep(pause).await;
        for held in shared.sessions.sweep(idle) {
            tokio::spawn(held.release());
        }
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>) {
    let turns = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // Owned here, so that the connections end with the gateway.
    let mut connections = JoinSet::new();
    loop {
        let Ok(turn) = turns.clone().acquire_owned().await else {
            return;
        };
        let Ok((stream, _)) = listener.accept().await else {
            // Out of file descriptors, most likely: wait for some to come back.
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        while connections.try_join_next().is_some() {}
        let shared = shared.clone();
        connections.spawn(async move {
            let _turn = turn;
            let service = service_fn(move |request| {
                let shared = shared.clone();
                async move { Ok::<_, Infallible>(answer(shared, request).await) }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(REQUEST_TIME)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

async fn answer(shared: Arc<Shared>, request: Request<Incoming>) -> Reply {
    let path = request.uri().path().to_owned();
    match (request.method(), path.as_str()) {
        (&Method::GET, "/health") => reply(
            StatusCode::OK,
            &json!({
                "ok": true,
                "service": "tether-gateway",
                "version": env!("CARGO_PKG_VERSION"),
                "rpcProtocolVersion": PROTOCOL,
                "instanceId": shared.instance,
                "capabilities": [],
            }),
        ),
        (&Method::POST, "/rpc") => rpc(shared, request).await,
        (&Method::GET, path) if path.starts_with("/artifacts/") => {
            let id = &path["/artifacts/".len()..];
            let file = bearer(request.headers())
                .and_then(|token| shared.sessions.take(&Caller::new(token), id));
            match file {
                Some(bytes) => secured(
                    Response::builder().header(header::CONTENT_TYPE, "image/png"),
                    Bytes::from(bytes),
                ),
                None => plain(StatusCode::NOT_FOUND, "There is no such file."),
            }
        }
        _ => plain(StatusCode::NOT_FOUND, "There is nothing here."),
    }
}

async fn rpc(shared: Arc<Shared>, request: Request<Incoming>) -> Reply {
    let Some(token) = bearer(request.headers()).map(str::to_owned) else {
        let refusal = Refusal::new("UNAUTHORIZED", "This gateway needs a device token.");
        return reply(StatusCode::UNAUTHORIZED, &refusal.reply(&Value::Null));
    };
    let body = Limited::new(request.into_body(), MAX_BODY).collect();
    let body = match tokio::time::timeout(REQUEST_TIME, body).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => return plain(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large."),
        Err(_) => return plain(StatusCode::REQUEST_TIMEOUT, "The request took too long."),
    };
    // The body repeats the token, so neither it nor a parsing error may ever be logged.
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return plain(StatusCode::BAD_REQUEST, "The request is not JSON.");
    };
    let id = message["id"].clone();
    let id = &id;
    // In a task of its own: a caller that hangs up must not cut off a step in the middle, after
    // which nobody could tell the Mac's answers apart.
    let outcome = tokio::spawn(async move { perform(&shared, &token, &message).await })
        .await
        .unwrap_or_else(|_| {
            Err(Refusal::new("COMMAND_FAILED", "The gateway failed.").after_sending())
        });
    match outcome {
        Ok(data) => reply(StatusCode::OK, &done(id, data)),
        Err(refusal) if refusal.code == "UNAUTHORIZED" => {
            reply(StatusCode::UNAUTHORIZED, &refusal.reply(id))
        }
        Err(refusal) => reply(StatusCode::OK, &refusal.reply(id)),
    }
}

async fn perform(shared: &Shared, token: &str, message: &Value) -> Result<Value, Refusal> {
    // The tool puts its own name in front.
    let method = message["method"].as_str().unwrap_or_default();
    if !method.ends_with(".command") {
        return Err(Refusal::new(
            "UNSUPPORTED_OPERATION",
            "This gateway answers commands only.",
        ));
    }
    let params = &message["params"];
    let invalid = || Refusal::new("INVALID_ARGS", "The command cannot be read.");
    let command = params["command"].as_str().ok_or_else(invalid)?;
    // A malformed target must never select the default hold for an install.
    if command == "install"
        && (!matches!(params["session"], Value::Null | Value::String(_))
            || !matches!(params["flags"], Value::Null | Value::Object(_)))
    {
        return Err(invalid());
    }
    let session = params["session"].as_str().unwrap_or("default");
    if session.is_empty() || session.len() > 256 {
        return Err(invalid());
    }
    let none = Map::new();
    let call = Call {
        token,
        caller: &Caller::new(token),
        session,
        command,
        positionals: params["positionals"].as_array().map_or(&[], Vec::as_slice),
        flags: params["flags"].as_object().unwrap_or(&none),
    };
    run(&shared.hub, &shared.sessions, &call).await
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

fn reply(status: StatusCode, body: &Value) -> Reply {
    secured(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json"),
        Bytes::from(body.to_string()),
    )
}

fn plain(status: StatusCode, text: &'static str) -> Reply {
    secured(
        Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8"),
        Bytes::from_static(text.as_bytes()),
    )
}

/// What a screen shows is private: nothing on the way may keep it.
fn secured(response: http::response::Builder, body: Bytes) -> Reply {
    response
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Full::new(body))
        .expect("the headers are fixed")
}
