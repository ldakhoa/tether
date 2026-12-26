//! A fake adb server for tests: speaks the smart-socket protocol on a Unix socket, answers
//! `shell,v2,raw:` and `exec:` through a function, and records every command it was sent.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::adb::Adb;

/// What the fake device answers to one command.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: u8,
}

impl Reply {
    pub fn ok(stdout: impl Into<Vec<u8>>) -> Self {
        Self {
            stdout: stdout.into(),
            ..Self::default()
        }
    }

    pub fn failed(stderr: &str, status: u8) -> Self {
        Self {
            stderr: stderr.as_bytes().to_vec(),
            status,
            ..Self::default()
        }
    }
}

/// The `exec:` streams a test speaks on itself: those whose command contains the text.
type Taken = Arc<Mutex<Option<(String, mpsc::UnboundedSender<UnixStream>)>>>;

pub type Answer = Arc<dyn Fn(&str) -> Reply + Send + Sync>;

/// A running fake: its socket and the commands it saw, in order.
#[derive(Clone)]
pub struct FakeAdb {
    pub socket: PathBuf,
    pub commands: Arc<Mutex<Vec<String>>>,
    taken: Taken,
    _folder: Arc<tempfile::TempDir>,
}

impl FakeAdb {
    pub async fn start(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let folder = tempfile::tempdir().unwrap();
        Self::start_at(folder.path().join("adb.sock"), Arc::new(folder), answer)
    }

    /// A fake on `socket`; `folder` is kept until the fake is dropped.
    pub fn start_at(
        socket: PathBuf,
        folder: Arc<tempfile::TempDir>,
        answer: impl Fn(&str) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let answer: Answer = Arc::new(answer);
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let commands = Arc::new(Mutex::new(Vec::new()));
        let seen = commands.clone();
        let taken = Taken::default();
        let takes = taken.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let answer = answer.clone();
                let seen = seen.clone();
                let takes = takes.clone();
                tokio::spawn(async move {
                    let _ = serve(socket, answer, seen, takes).await;
                });
            }
        });
        Self {
            socket,
            commands,
            taken,
            _folder: folder,
        }
    }

    /// A client of this fake.
    pub fn adb(&self) -> Adb {
        Adb::new(&self.socket)
    }

    /// Gives every later `exec:` stream whose command contains `part` to the caller.
    pub fn take(&self, part: &str) -> mpsc::UnboundedReceiver<UnixStream> {
        let (sender, streams) = mpsc::unbounded_channel();
        *self.taken.lock().unwrap() = Some((part.to_owned(), sender));
        streams
    }

    pub fn commands(&self) -> Vec<String> {
        self.commands.lock().unwrap().clone()
    }

    /// Whether a command containing `part` was sent.
    pub fn saw(&self, part: &str) -> bool {
        self.commands().iter().any(|command| command.contains(part))
    }
}

async fn request(socket: &mut UnixStream) -> std::io::Result<String> {
    let mut length = [0u8; 4];
    socket.read_exact(&mut length).await?;
    let length =
        usize::from_str_radix(std::str::from_utf8(&length).unwrap_or("0"), 16).unwrap_or(0);
    let mut body = vec![0u8; length];
    socket.read_exact(&mut body).await?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

async fn serve(
    mut socket: UnixStream,
    answer: Answer,
    seen: Arc<Mutex<Vec<String>>>,
    taken: Taken,
) -> std::io::Result<()> {
    let first = request(&mut socket).await?;
    if !first.starts_with("host:transport:") {
        // Host services: answer `host:version` and nothing else.
        socket.write_all(b"OKAY0004002a").await?;
        return Ok(());
    }
    socket.write_all(b"OKAY").await?;
    let service = request(&mut socket).await?;
    socket.write_all(b"OKAY").await?;
    if let Some(command) = service.strip_prefix("shell,v2,raw:") {
        seen.lock().unwrap().push(command.to_owned());
        let reply = answer(command);
        let mut out = Vec::new();
        for (id, data) in [(1u8, &reply.stdout), (2u8, &reply.stderr)] {
            if !data.is_empty() {
                out.push(id);
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(data);
            }
        }
        out.push(3);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(reply.status);
        socket.write_all(&out).await?;
        // Read the client's packets until it closes.
        let mut sink = [0u8; 1024];
        while socket.read(&mut sink).await.unwrap_or(0) > 0 {}
    } else if let Some(command) = service.strip_prefix("exec:") {
        seen.lock().unwrap().push(command.to_owned());
        if let Some((part, sender)) = &*taken.lock().unwrap()
            && command.contains(part.as_str())
        {
            let _ = sender.send(socket);
            return Ok(());
        }
        // Like the real server, drop the reply when the client closes its write half first.
        let mut sink = [0u8; 1024];
        while let Ok(read) = timeout(Duration::from_millis(50), socket.read(&mut sink)).await {
            if read? == 0 {
                return Ok(());
            }
        }
        let reply = answer(command);
        socket.write_all(&reply.stdout).await?;
        socket.shutdown().await?;
    }
    Ok(())
}
