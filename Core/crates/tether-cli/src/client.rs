//! A minimal JSON-RPC client for Tether's Unix socket and HTTP bridge.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use http::HeaderValue;
use serde_json::{Value, json};
use tether_core::terminal::{Answer, Question};

use crate::http_client::HttpClient;
use crate::remote_connect::RemoteUrl;
use crate::terminal::Asker;

/// Printed lines are cut here, so a screenshot's base64 does not flood `--verbose`.
const VERBOSE_LINE_LIMIT: usize = 600;

pub use tether_fleet_client::http_client::RpcError;

pub struct Client {
    transport: Transport,
    next_id: i64,
    verbose: bool,
    /// Answers the server's questions for the person at this command's terminal
    /// ([`tether_core::terminal::METHOD`]); `None` when nobody is there.
    asker: Option<Box<dyn Asker>>,
    /// Says "Asking for approval…" on standard error when the server puts a question about the
    /// call to the host's person ([`tether_core::terminal::ASKING`]).
    pub announces_questions: bool,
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
            asker: None,
            announces_questions: false,
        }
    }

    /// Lets the server ask the person at this command's terminal. Only for the socket: the HTTP
    /// transport cannot carry a request from the server.
    pub fn set_asker(&mut self, asker: Box<dyn Asker>) {
        if matches!(self.transport, Transport::Socket(_)) {
            self.asker = Some(asker);
        }
    }

    /// A second handle on the socket, for another thread to hang up with while a call waits:
    /// Tether cancels a call whose connection closes. `None` over HTTP.
    pub fn hang_up_handle(&self) -> Option<UnixStream> {
        match &self.transport {
            Transport::Socket(socket) => socket.stream.try_clone().ok(),
            Transport::Http(_) => None,
        }
    }

    /// Whether the server may ask this command's person ([`Client::set_asker`]).
    pub fn can_ask(&self) -> bool {
        self.asker.is_some()
    }

    /// The reply to a server request: ping, a question for the person at this terminal, or
    /// "method not found".
    fn answer_server(&mut self, method: &Value, id: &Value, params: Option<&Value>) -> Value {
        if method == "ping" {
            return json!({"jsonrpc": "2.0", "id": id, "result": {}});
        }
        if method == tether_core::terminal::METHOD
            && let Some(asker) = self.asker.as_mut()
        {
            let question = params.and_then(|p| serde_json::from_value::<Question>(p.clone()).ok());
            let answer = question.and_then(|question| match question {
                Question::Passcode { client, device } => {
                    asker.ask_passcode(&client, &device).map(Answer::from)
                }
                question => asker.ask(&question).map(Answer::from),
            });
            return match answer {
                Some(answer) => json!({"jsonrpc": "2.0", "id": id, "result": answer}),
                None => json!({"jsonrpc": "2.0", "id": id, "error":
                    {"code": -32603, "message": "Nobody answered in the terminal."}}),
            };
        }
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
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
            asker: None,
            announces_questions: false,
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
        match without_passcode(message) {
            Some(shown) => self.trace("→", shown.to_string().as_bytes()),
            None => self.trace("→", &line),
        }
        match &mut self.transport {
            Transport::Socket(socket) => socket.send(line),
            Transport::Http(http) => http.post(line, timeout).map(|_| ()),
        }
    }
}

/// `message` as `--verbose` prints it, when it is the answer that carries a passcode.
fn without_passcode(message: &Value) -> Option<Value> {
    message.pointer("/result/passcode")?;
    let mut shown = message.clone();
    shown["result"]["passcode"] = json!("(hidden)");
    Some(shown)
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
            // macOS refuses the option (EINVAL) once the peer has closed its end; what it sent
            // before closing is still there to read, and the read after it ends at once.
            match self
                .stream
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
            {
                Err(e) if e.kind() != std::io::ErrorKind::InvalidInput => {
                    return Err(RpcError::Io(e.to_string()));
                }
                _ => {}
            }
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
        let mut deadline = Instant::now() + timeout;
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
            // A request from the server (ping, a question for the person): answer it so it does
            // not wait on us. Time spent waiting for the person does not count against `timeout`.
            if let (Some(method), Some(request_id)) = (message.get("method"), message.get("id")) {
                let asked = Instant::now();
                let answer = self.answer_server(method, request_id, message.get("params"));
                deadline += asked.elapsed();
                self.send(&answer, timeout)?;
                continue;
            }
            if message.get("id").is_none()
                && message.get("method").and_then(Value::as_str)
                    == Some(tether_core::terminal::ASKING)
            {
                if self.announces_questions {
                    eprintln!("Asking for approval…");
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::tests::{FakeConsole, open_url};
    use crate::terminal::{answer, ask_passcode};
    use std::io::{BufRead, BufReader};
    use tether_core::terminal::{METHOD, PasscodeReply, Reply};

    /// Answers from a fake terminal, as the real one does from `/dev/tty`.
    struct Scripted(FakeConsole);

    impl Asker for Scripted {
        fn ask(&mut self, question: &Question) -> Option<Reply> {
            answer(question, &mut self.0)
        }

        fn ask_passcode(&mut self, client: &str, device: &str) -> Option<PasscodeReply> {
            ask_passcode(client, device, &mut self.0)
        }
    }

    /// Plays a server that puts `question` to the client in the middle of a call, then replies
    /// to the call with what the client answered. Returns that answer.
    fn serve_one_question(stream: UnixStream, question: Value) -> std::thread::JoinHandle<Value> {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut write = stream;
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let call: Value = serde_json::from_str(&line).unwrap();
            let ask = json!({"jsonrpc": "2.0", "id": 77, "method": METHOD, "params": question});
            writeln!(write, "{ask}").unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            let done = json!({"jsonrpc": "2.0", "id": call["id"], "result": {"content": []}});
            writeln!(write, "{done}").unwrap();
            reply
        })
    }

    fn call_with(asker: Option<FakeConsole>, question: Value) -> Value {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let server = serve_one_question(theirs, question);
        let mut client = Client::new(ours, false);
        if let Some(console) = asker {
            client.set_asker(Box::new(Scripted(console)));
        }
        client
            .request(
                "tools/call",
                json!({"name": "open_url"}),
                Duration::from_secs(5),
            )
            .unwrap();
        server.join().unwrap()
    }

    #[test]
    fn the_person_at_the_terminal_answers_the_servers_question() {
        let question = serde_json::to_value(open_url()).unwrap();
        let yes = call_with(Some(FakeConsole::typing(&["y"])), question.clone());
        assert_eq!(
            yes,
            json!({"jsonrpc": "2.0", "id": 77, "result": {"answer": "yes"}})
        );
        let no = call_with(Some(FakeConsole::typing(&["n"])), question.clone());
        assert_eq!(no["result"], json!({"answer": "no"}));
        // The terminal closed before an answer: an error, which the server reads as nobody.
        let gone = call_with(Some(FakeConsole::default()), question.clone());
        assert!(gone.get("error").is_some(), "{gone}");
        // Without a person at the terminal the client does not know the method at all.
        let none = call_with(None, question);
        assert_eq!(none["error"]["code"], -32601);
    }

    #[test]
    fn a_typed_passcode_goes_back_to_the_server_and_not_to_the_verbose_lines() {
        let question = json!({"kind": "passcode", "client": "tether-cli", "device": "Test iPhone"});
        let typed = call_with(Some(FakeConsole::typing_hidden("482913")), question.clone());
        assert_eq!(
            typed,
            json!({"jsonrpc": "2.0", "id": 77, "result": {"answer": "yes", "passcode": "482913"}})
        );
        let shown = without_passcode(&typed).unwrap();
        assert_eq!(
            shown["result"],
            json!({"answer": "yes", "passcode": "(hidden)"})
        );

        let declined = call_with(Some(FakeConsole::typing_hidden("")), question.clone());
        assert_eq!(declined["result"], json!({"answer": "no"}));
        assert_eq!(without_passcode(&declined), None);
        // No hidden entry: an error, which the server reads as nobody.
        let gone = call_with(Some(FakeConsole::typing(&["482913"])), question.clone());
        assert!(gone.get("error").is_some(), "{gone}");
        let none = call_with(None, question);
        assert_eq!(none["error"]["code"], -32601);
    }

    #[test]
    fn only_a_terminal_declares_the_capability() {
        let with = crate::session::initialize_params(true, None);
        assert_eq!(
            with["capabilities"],
            json!({"experimental": {tether_core::terminal::CAPABILITY: {}}})
        );
        let without = crate::session::initialize_params(false, None);
        assert_eq!(without["capabilities"], json!({}));
        // Never the generic MCP form capability, which an agent's own client could answer.
        assert!(with["capabilities"].get("elicitation").is_none());
        // The agent that runs the command is named beside it, for run_goal.
        let named = crate::session::initialize_params(false, Some("codex"));
        assert_eq!(
            named["capabilities"],
            json!({"experimental": {tether_core::goal::AGENT_CAPABILITY: {"source": "codex"}}})
        );
    }

    #[test]
    fn the_http_transport_never_asks() {
        let url = crate::remote_connect::RemoteUrl::parse("https://example.com/mcp").unwrap();
        let mut client =
            Client::remote(url, HeaderValue::from_static("Bearer x"), false).expect("a client");
        client.set_asker(Box::new(Scripted(FakeConsole::typing(&["y"]))));
        assert!(!client.can_ask());
    }
}
