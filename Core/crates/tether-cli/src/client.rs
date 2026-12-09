//! A minimal JSON-RPC client for Tether's Unix socket and HTTP bridge.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use http::HeaderValue;
use serde_json::{Value, json};

use crate::http_client::HttpClient;
use crate::remote_connect::RemoteUrl;

/// Printed lines are cut here, so a screenshot's base64 does not flood `--verbose`.
const VERBOSE_LINE_LIMIT: usize = 600;

#[derive(Debug)]
pub enum RpcError {
    /// The server answered with a JSON-RPC error.
    Server {
        code: i64,
        message: String,
    },
    TimedOut,
    /// The server hung up.
    Closed,
    Io(String),
    Protocol(String),
}

pub struct Client {
    transport: Transport,
    next_id: i64,
    verbose: bool,
}

enum Transport {
    Socket(Socket),
    Http(Box<HttpClient>),
}

struct Socket {
    stream: UnixStream,
    buffer: Vec<u8>,
}

impl Client {
    pub fn new(stream: UnixStream, verbose: bool) -> Self {
        Self {
            transport: Transport::Socket(Socket {
                stream,
                buffer: Vec::new(),
            }),
            next_id: 1,
            verbose,
        }
    }

    pub fn remote(
        url: RemoteUrl,
        authorization: HeaderValue,
        verbose: bool,
    ) -> Result<Self, RpcError> {
        Ok(Self {
            transport: Transport::Http(Box::new(HttpClient::new(url, authorization)?)),
            next_id: 1,
            verbose,
        })
    }

    pub fn set_protocol(&mut self, version: &str) {
        if let Transport::Http(http) = &mut self.transport {
            http.set_protocol(version);
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.transport, Transport::Http(_))
    }
    fn trace(&self, arrow: &str, line: &[u8]) {
        trace(self.verbose, arrow, line);
    }

    fn send(&mut self, message: &Value, timeout: Duration) -> Result<(), RpcError> {
        let line = serde_json::to_vec(message).map_err(|e| RpcError::Protocol(e.to_string()))?;
        self.trace("→", &line);
        match &mut self.transport {
            Transport::Socket(socket) => socket.send(line),
            Transport::Http(http) => http.post(line, timeout).map(|_| ()),
        }
    }
}

fn trace(verbose: bool, arrow: &str, line: &[u8]) {
    if !verbose {
        return;
    }
    let text = String::from_utf8_lossy(line);
    if text.chars().count() > VERBOSE_LINE_LIMIT {
        let head: String = text.chars().take(VERBOSE_LINE_LIMIT).collect();
        eprintln!("{arrow} {head}… ({} bytes)", line.len());
    } else {
        eprintln!("{arrow} {text}");
    }
}

impl Socket {
    fn send(&mut self, mut line: Vec<u8>) -> Result<(), RpcError> {
        line.push(b'\n');
        self.stream
            .write_all(&line)
            .and_then(|()| self.stream.flush())
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset => {
                    RpcError::Closed
                }
                _ => RpcError::Io(e.to_string()),
            })
    }

    fn read_message(&mut self, deadline: Instant, verbose: bool) -> Result<Value, RpcError> {
        loop {
            if let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                let line = &line[..end];
                if line.is_empty() {
                    continue;
                }
                trace(verbose, "←", line);
                return serde_json::from_slice(line)
                    .map_err(|e| RpcError::Protocol(format!("not JSON: {e}")));
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(RpcError::TimedOut)?;
            self.stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
                .map_err(|e| RpcError::Io(e.to_string()))?;
            let mut chunk = vec![0u8; 64 * 1024];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(RpcError::Closed),
                Ok(count) => self.buffer.extend_from_slice(&chunk[..count]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Err(RpcError::TimedOut);
                }
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                    return Err(RpcError::Closed);
                }
                Err(e) => return Err(RpcError::Io(e.to_string())),
            }
        }
    }
}

/// Reads the result or JSON-RPC error of a request whose ID has already been checked.
fn result(message: Value) -> Result<Value, RpcError> {
    if let Some(error) = message.get("error") {
        return Err(RpcError::Server {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_owned(),
        });
    }
    message
        .get("result")
        .cloned()
        .ok_or_else(|| RpcError::Protocol("a reply with neither result nor error".into()))
}

impl Client {
    /// Sends a request and waits for its answer. Gives up (and tells the server to stop) when
    /// `timeout` runs out.
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Transport::Http(http) = &mut self.transport {
            let body =
                serde_json::to_vec(&request).map_err(|e| RpcError::Protocol(e.to_string()))?;
            trace(self.verbose, "→", &body);
            let response = http.post(body, timeout)?;
            self.trace("←", &response);
            let response: Value = serde_json::from_slice(&response)
                .map_err(|e| RpcError::Protocol(format!("not JSON: {e}")))?;
            if response.get("id") != Some(&json!(id)) {
                return Err(RpcError::Protocol(
                    "reply ID does not match the request".into(),
                ));
            }
            return result(response);
        }

        self.send(&request, timeout)?;
        let deadline = Instant::now() + timeout;
        loop {
            let Transport::Socket(socket) = &mut self.transport else {
                unreachable!("HTTP request handled above");
            };
            let message = match socket.read_message(deadline, self.verbose) {
                Err(RpcError::TimedOut) => {
                    let _ = self.notify(
                        "notifications/cancelled",
                        json!({"requestId": id, "reason": "tether: timed out waiting for the answer"}),
                        timeout,
                    );
                    return Err(RpcError::TimedOut);
                }
                other => other?,
            };
            // A request from the server (ping): answer it so it does not wait on us.
            if let (Some(method), Some(request_id)) = (message.get("method"), message.get("id")) {
                let answer = if method == "ping" {
                    json!({"jsonrpc": "2.0", "id": request_id, "result": {}})
                } else {
                    json!({"jsonrpc": "2.0", "id": request_id, "error": {"code": -32601, "message": "Method not found"}})
                };
                self.send(&answer, timeout)?;
                continue;
            }
            if message.get("id") == Some(&json!(id)) {
                return result(message);
            }
        }
    }

    pub fn notify(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<(), RpcError> {
        self.send(
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
            timeout,
        )
    }
}
