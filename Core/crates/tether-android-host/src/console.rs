//! The emulator's text console on its loopback console port: one command per line, each
//! answered with lines and then "OK" or "KO: <reason>". Port of the Swift `EmulatorConsole`.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::HostError;

/// The longest reply line the host reads; a console that sends more is not an emulator's.
const MAX_LINE: usize = 64 * 1024;
const MAX_LINES: usize = 1000;

/// One signed-in console connection. Commands are sent one at a time.
#[derive(Debug)]
pub struct Console {
    stream: Mutex<BufReader<TcpStream>>,
    limit: Duration,
}

impl Console {
    /// Connects to the console on `port` and signs in with `token` when it asks for one.
    pub async fn connect(
        port: u16,
        token: Option<&str>,
        limit: Duration,
    ) -> Result<Self, HostError> {
        let stream = timeout(
            limit.min(Duration::from_secs(5)),
            TcpStream::connect(("127.0.0.1", port)),
        )
        .await
        .map_err(|_| HostError::TimedOut("the emulator console".into()))??;
        stream.set_nodelay(true).ok();
        let console = Self {
            stream: Mutex::new(BufReader::new(stream)),
            limit,
        };
        let greeting = {
            let mut stream = console.stream.lock().await;
            timeout(limit, read_reply(&mut stream))
                .await
                .map_err(|_| HostError::TimedOut("the emulator console".into()))??
        };
        if !greeting.starts_with("Android Console:") {
            return Err(HostError::Console(format!(
                "Port {port} is not an Android emulator console."
            )));
        }
        if greeting.contains("Authentication required") {
            let Some(token) = token else {
                return Err(HostError::Console(
                    "it asks for a token, and the emulator wrote none.".into(),
                ));
            };
            console.command(&format!("auth {token}")).await?;
        }
        Ok(console)
    }

    /// Sends one command and returns the text before its "OK".
    pub async fn command(&self, line: &str) -> Result<String, HostError> {
        if line.contains(['\r', '\n']) {
            return Err(HostError::Console("a command must be one line.".into()));
        }
        let mut stream = self.stream.lock().await;
        let work = async {
            stream
                .get_mut()
                .write_all(format!("{line}\r\n").as_bytes())
                .await?;
            read_reply(&mut stream).await
        };
        timeout(self.limit, work)
            .await
            .map_err(|_| HostError::TimedOut("the emulator console".into()))?
    }

    /// Says goodbye; the console closes the connection.
    pub async fn close(&self) {
        let mut stream = self.stream.lock().await;
        let _ = stream.get_mut().write_all(b"quit\r\n").await;
    }
}

async fn read_reply(stream: &mut BufReader<TcpStream>) -> Result<String, HostError> {
    let mut lines = Vec::new();
    loop {
        let mut raw = Vec::new();
        let count = (&mut *stream)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut raw)
            .await?;
        if count == 0 {
            // Not a refusal: the connection is gone and must not be used again.
            return Err(HostError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the emulator console closed the connection.",
            )));
        }
        if raw.len() > MAX_LINE || lines.len() > MAX_LINES {
            return Err(HostError::OutputTooLarge(MAX_LINE));
        }
        let line = String::from_utf8_lossy(&raw).trim().to_owned();
        if line == "OK" {
            return Ok(lines.join("\n"));
        }
        if let Some(reason) = line.strip_prefix("KO") {
            let reason =
                reason.trim_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation());
            return Err(HostError::Console(reason.to_owned()));
        }
        lines.push(line);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tokio::net::TcpListener;

    /// A console that wants `token`, then answers each command from `answers` (a reply without
    /// "OK"/"KO" gets "OK" added), recording what it was sent.
    pub async fn fake_console(
        token: &'static str,
        answers: Vec<(&'static str, &'static str)>,
    ) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let record = record.clone();
                let answers = answers.clone();
                tokio::spawn(async move {
                    let mut socket = BufReader::new(socket);
                    socket
                        .get_mut()
                        .write_all(b"Android Console: Authentication required\r\nAndroid Console: type 'auth <auth_token>' to authenticate\r\nOK\r\n")
                        .await
                        .unwrap();
                    let mut signed_in = false;
                    loop {
                        let mut line = String::new();
                        if socket.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let line = line.trim().to_owned();
                        if line == "quit" {
                            return;
                        }
                        let reply = if let Some(given) = line.strip_prefix("auth ") {
                            signed_in = given == token;
                            if signed_in {
                                "Android Console: you can now use commands\r\nOK\r\n".to_owned()
                            } else {
                                "KO: authentication token does not match\r\n".to_owned()
                            }
                        } else if !signed_in {
                            "KO: unknown command, try 'help'\r\n".to_owned()
                        } else {
                            record.lock().unwrap().push(line.clone());
                            match answers
                                .iter()
                                .find(|(command, _)| line.starts_with(command))
                            {
                                Some((_, reply)) if reply.starts_with("SLOW ") => {
                                    // Answers late, as a busy emulator does.
                                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                                    format!("{}\r\nOK\r\n", &reply[5..])
                                }
                                Some((_, reply)) if reply.starts_with("KO") => {
                                    format!("{reply}\r\n")
                                }
                                Some((_, "")) => "OK\r\n".to_owned(),
                                Some((_, reply)) => format!("{reply}\r\nOK\r\n"),
                                None => "OK\r\n".to_owned(),
                            }
                        };
                        socket.get_mut().write_all(reply.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        (port, seen)
    }

    #[tokio::test]
    async fn signs_in_and_runs_commands() {
        let (port, seen) = fake_console(
            "secret",
            vec![
                ("avd name", "TetherTest-A"),
                ("geo fix", "KO: bad coordinates."),
            ],
        )
        .await;
        let console = Console::connect(port, Some("secret"), Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(console.command("avd name").await.unwrap(), "TetherTest-A");
        let error = console.command("geo fix 500 500").await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The emulator console refused: bad coordinates"
        );
        assert!(console.command("sms send 1\nkill").await.is_err());
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["avd name", "geo fix 500 500"]
        );
    }

    #[tokio::test]
    async fn a_wrong_token_is_refused() {
        let (port, _) = fake_console("secret", vec![]).await;
        let error = Console::connect(port, Some("guess"), Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("token does not match"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_silent_port_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut sink = [0u8; 16];
            let _ = socket.read(&mut sink).await;
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let error = Console::connect(port, None, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(error, HostError::TimedOut(_)), "{error}");
    }
}
