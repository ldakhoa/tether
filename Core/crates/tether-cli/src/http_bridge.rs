//! Bridges authenticated HTTP requests to the running MCP socket. Each HTTP session owns one
//! Unix connection, so initialization, approvals and tool state have the usual MCP lifetime.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use ring::digest::{Digest, SHA256, digest};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixStream};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use tether_core::server::LOCAL_METHODS;

use crate::remote_connect::random_token;

pub(crate) use tether_fleet_client::http_client::{MAX_RESPONSE, SESSION_HEADER};
const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 128;
const MAX_SESSIONS: usize = 128;
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const AUTH_WINDOW: Duration = Duration::from_secs(60);
const AUTH_FAILURES: usize = 10;

type Reply = Response<Full<Bytes>>;

pub struct Bridge {
    listener: TcpListener,
    state: Arc<State>,
}

struct State {
    socket: PathBuf,
    token: Digest,
    // The bridge binds to IPv4 loopback. Local forwards share that peer address, and forwarded
    // address headers are untrusted, so all requests share one bucket.
    failures: Mutex<VecDeque<Instant>>,
    sessions: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    last_used: Instant,
    connection: Arc<Connection>,
}

struct Connection {
    socket: tokio::sync::Mutex<Option<BufReader<UnixStream>>>,
    cancelled: CancellationToken,
}

impl Bridge {
    pub async fn bind(socket: PathBuf, port: u16, token: &str) -> io::Result<Self> {
        Ok(Self {
            listener: TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?,
            state: Arc::new(State {
                socket,
                token: digest(&SHA256, token.as_bytes()),
                failures: Mutex::default(),
                sessions: Mutex::default(),
            }),
        })
    }

    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self) -> io::Result<()> {
        let mut connections = JoinSet::new();
        let mut reap = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                _ = reap.tick() => {
                    self.state.sessions.lock().unwrap().retain(|_, entry| {
                        Arc::strong_count(&entry.connection) > 1 || entry.last_used.elapsed() < IDLE_TIMEOUT
                    });
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
                accepted = self.listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    let (stream, _) = accepted?;
                    let state = self.state.clone();
                    connections.spawn(async move {
                        let service = service_fn(move |request| {
                            let state = state.clone();
                            async move { Ok::<_, std::convert::Infallible>(state.handle(request).await) }
                        });
                        let _ = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(10))
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
            }
        }
    }
}

impl State {
    fn authenticate(&self, headers: &HeaderMap, now: Instant) -> Result<(), StatusCode> {
        let mut failures = self.failures.lock().unwrap();
        while failures
            .front()
            .is_some_and(|at| now.duration_since(*at) >= AUTH_WINDOW)
        {
            failures.pop_front();
        }
        if failures.len() >= AUTH_FAILURES {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let mut values = headers.get_all(AUTHORIZATION).iter();
        let valid = values.next().is_some_and(|header| {
            values.next().is_none()
                && header
                    .to_str()
                    .ok()
                    .and_then(|text| text.split_once(' '))
                    .is_some_and(|(scheme, token)| {
                        scheme.eq_ignore_ascii_case("Bearer") && matches_token(&self.token, token)
                    })
        });
        if valid {
            Ok(())
        } else {
            failures.push_back(now);
            Err(StatusCode::UNAUTHORIZED)
        }
    }

    async fn handle(&self, request: Request<Incoming>) -> Reply {
        if let Err(status) = self.authenticate(request.headers(), Instant::now()) {
            let mut reply = empty(status);
            let headers = reply.headers_mut();
            if status == StatusCode::UNAUTHORIZED {
                headers.insert(WWW_AUTHENTICATE, "Bearer".parse().unwrap());
            } else {
                headers.insert(RETRY_AFTER, "60".parse().unwrap());
            }
            return reply;
        }
        if request.uri().query().is_some() {
            return empty(StatusCode::BAD_REQUEST);
        }
        match (request.method(), request.uri().path()) {
            (&Method::GET, "/health") => {
                if UnixStream::connect(&self.socket).await.is_err() {
                    return empty(StatusCode::BAD_GATEWAY);
                }
                json_reply(br#"{"status":"ok"}"#.as_slice())
            }
            (&Method::POST, "/mcp") => self.post(request).await,
            (&Method::DELETE, "/mcp") => {
                let Some(id) = session_id(request.headers()) else {
                    return empty(StatusCode::BAD_REQUEST);
                };
                if let Some(entry) = self.sessions.lock().unwrap().remove(id) {
                    entry.connection.cancelled.cancel();
                    empty(StatusCode::NO_CONTENT)
                } else {
                    empty(StatusCode::NOT_FOUND)
                }
            }
            (_, "/mcp" | "/health") => empty(StatusCode::METHOD_NOT_ALLOWED),
            _ => empty(StatusCode::NOT_FOUND),
        }
    }

    async fn post(&self, request: Request<Incoming>) -> Reply {
        let (parts, body) = request.into_parts();
        let body = match tokio::time::timeout(
            Duration::from_secs(30),
            Limited::new(body, MAX_BODY).collect(),
        )
        .await
        {
            Ok(Ok(body)) => body.to_bytes(),
            Ok(Err(error)) if error.is::<http_body_util::LengthLimitError>() => {
                return empty(StatusCode::PAYLOAD_TOO_LARGE);
            }
            Ok(Err(_)) => return empty(StatusCode::BAD_REQUEST),
            Err(_) => return empty(StatusCode::REQUEST_TIMEOUT),
        };
        let Ok(message) = serde_json::from_slice::<Value>(&body) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return empty(StatusCode::BAD_REQUEST);
        }
        let id = message.get("id");
        if id.is_some_and(|id| !id.is_string() && !id.is_i64() && !id.is_u64()) {
            return empty(StatusCode::BAD_REQUEST);
        }
        // Shutting down everyone's devices is for the person at the Mac, never for a remote client.
        let method = message.get("method").and_then(Value::as_str);
        if method.is_some_and(|method| LOCAL_METHODS.contains(&method)) {
            let Some(id) = id else {
                return empty(StatusCode::ACCEPTED);
            };
            return json_reply(method_not_found(id).to_string());
        }
        let id_header = session_id(&parts.headers);
        if id_header.is_none()
            && message.get("method").and_then(Value::as_str) == Some("initialize")
            && id.is_some()
        {
            return self.initialize(&message, id).await;
        }
        let Some(session_id) = id_header else {
            return empty(StatusCode::BAD_REQUEST);
        };
        let connection = {
            let mut sessions = self.sessions.lock().unwrap();
            let Some(entry) = sessions.get_mut(session_id) else {
                return empty(StatusCode::NOT_FOUND);
            };
            entry.last_used = Instant::now();
            entry.connection.clone()
        };
        match connection.exchange(&message, id).await {
            Ok(Some(bytes)) => json_reply(bytes),
            Ok(None) => empty(StatusCode::ACCEPTED),
            Err(_) => {
                self.sessions.lock().unwrap().remove(session_id);
                empty(StatusCode::BAD_GATEWAY)
            }
        }
    }

    async fn initialize(&self, message: &Value, id: Option<&Value>) -> Reply {
        let Ok(socket) = UnixStream::connect(&self.socket).await else {
            return empty(StatusCode::BAD_GATEWAY);
        };
        let connection = Arc::new(Connection {
            socket: tokio::sync::Mutex::new(Some(BufReader::new(socket))),
            cancelled: CancellationToken::new(),
        });
        let Ok(Ok(Some(bytes))) =
            tokio::time::timeout(Duration::from_secs(30), connection.exchange(message, id)).await
        else {
            return empty(StatusCode::BAD_GATEWAY);
        };
        let Ok(session_id) = random_token() else {
            return empty(StatusCode::INTERNAL_SERVER_ERROR);
        };
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.len() >= MAX_SESSIONS {
            return empty(StatusCode::SERVICE_UNAVAILABLE);
        }
        let mut reply = json_reply(bytes);
        reply
            .headers_mut()
            .insert(SESSION_HEADER, session_id.parse().unwrap());
        sessions.insert(
            session_id,
            Entry {
                last_used: Instant::now(),
                connection,
            },
        );
        reply
    }
}

impl Connection {
    async fn exchange(&self, message: &Value, id: Option<&Value>) -> io::Result<Option<Vec<u8>>> {
        let mut slot = self.socket.lock().await;
        let mut socket = slot.take().ok_or(io::ErrorKind::BrokenPipe)?;
        // Dropping an interrupted exchange closes its socket. The MCP server cancels work when
        // its peer closes, and no later request can pick up a partially read reply.
        let reply = tokio::select! {
            biased;
            _ = self.cancelled.cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            reply = forward(&mut socket, message, id) => reply?,
        };
        *slot = Some(socket);
        Ok(reply)
    }
}

async fn forward(
    socket: &mut BufReader<UnixStream>,
    message: &Value,
    id: Option<&Value>,
) -> io::Result<Option<Vec<u8>>> {
    send_line(socket, message).await?;
    // Notifications and replies to server messages have no JSON-RPC response.
    let Some(id) = id.filter(|_| message.get("method").is_some()) else {
        return Ok(None);
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        socket
            .take(MAX_RESPONSE as u64 + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if line.len() > MAX_RESPONSE || line.pop() != Some(b'\n') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let response: Value = serde_json::from_slice(&line)?;
        if let (Some(method), Some(server_id)) = (response.get("method"), response.get("id")) {
            let answer = if method == "ping" {
                json!({"jsonrpc": "2.0", "id": server_id, "result": {}})
            } else {
                method_not_found(server_id)
            };
            send_line(socket, &answer).await?;
        } else if response.get("id") == Some(id) {
            return Ok(Some(line));
        }
    }
}

fn method_not_found(id: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
}

async fn send_line(socket: &mut BufReader<UnixStream>, message: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    socket.get_mut().write_all(&line).await
}

fn session_id(headers: &HeaderMap) -> Option<&str> {
    headers.get(SESSION_HEADER)?.to_str().ok()
}

#[allow(deprecated)]
fn matches_token(expected: &Digest, token: &str) -> bool {
    let actual = digest(&SHA256, token.as_bytes());
    ring::constant_time::verify_slices_are_equal(expected.as_ref(), actual.as_ref()).is_ok()
}

fn empty(status: StatusCode) -> Reply {
    Response::builder()
        .status(status)
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::new()))
        .unwrap()
}

fn json_reply(bytes: impl Into<Bytes>) -> Reply {
    Response::builder()
        .header(CONTENT_TYPE, "application/json")
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(bytes.into()))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_failures_leave_the_loopback_bucket_even_after_lockout() {
        let state = State {
            socket: PathBuf::new(),
            token: digest(&SHA256, b"example"),
            failures: Mutex::default(),
            sessions: Mutex::default(),
        };
        let now = Instant::now();
        for _ in 0..AUTH_FAILURES {
            assert_eq!(
                state.authenticate(&HeaderMap::new(), now),
                Err(StatusCode::UNAUTHORIZED)
            );
        }
        let headers = HeaderMap::from_iter([(AUTHORIZATION, "Bearer example".parse().unwrap())]);
        assert_eq!(
            state.authenticate(&headers, now),
            Err(StatusCode::TOO_MANY_REQUESTS)
        );
        assert_eq!(state.authenticate(&headers, now + AUTH_WINDOW), Ok(()));
    }
}
