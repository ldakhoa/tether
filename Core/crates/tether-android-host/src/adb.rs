//! The adb server the worker runs for itself, and a client for its socket protocol.
//!
//! The server listens on a Unix socket in the worker's private folder, not on a TCP port: a TCP
//! adb server has no sign-in, so every guest on the machine (through `10.0.2.2`) and every other
//! user would reach it. It keeps its key in the private HOME and starts with USB, network
//! discovery and the scan for emulators on the usual ports turned off: it knows only the
//! emulator the worker starts, which the worker registers with it. Every request is bounded in
//! time and in how much it may read, and passes the lease's [`Gate`].

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::time::{Instant, timeout};

use crate::HostError;
use crate::gate::Gate;
use crate::process::ProcessIdentity;
use crate::world::{Marker, MarkerKind, World, log_tail, stop_process};

/// How much a shell command's standard output may hold before the host stops reading.
pub const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
/// How much an `exec:` reply may hold (a screenshot of a large tablet fits).
pub const EXEC_LIMIT: usize = 96 * 1024 * 1024;
/// How long a command runs when the caller gives no time.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest request adb accepts: four hex digits of length.
pub const REQUEST_LIMIT: usize = 0xFFFF;

/// What a shell command printed and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// `None` when the device closed the stream without an exit status.
    pub status: Option<i32>,
}

impl ShellOutput {
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn error_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    pub fn succeeded(&self) -> bool {
        self.status == Some(0)
    }

    /// One line on why the command failed: its error output, else its output, else its status.
    pub fn failure_message(&self) -> String {
        let error = self.error_text();
        if !error.trim().is_empty() {
            return error.trim().to_owned();
        }
        let output = self.output();
        if !output.trim().is_empty() {
            return output.trim().to_owned();
        }
        match self.status {
            Some(status) => format!("exit status {status}"),
            None => "the device closed the connection".into(),
        }
    }
}

/// A client of the worker's adb server, on its socket.
#[derive(Debug, Clone)]
pub struct Adb {
    socket: PathBuf,
    gate: Option<Arc<Gate>>,
}

impl Adb {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            gate: None,
        }
    }

    /// The same client, whose requests stop passing once `gate` ends.
    pub fn gated(&self, gate: Arc<Gate>) -> Self {
        Self {
            socket: self.socket.clone(),
            gate: Some(gate),
        }
    }

    /// Runs one request through the lease's gate, when this client has one.
    pub async fn gated_run<T>(
        &self,
        work: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError> {
        match &self.gate {
            Some(gate) => gate.run(work).await,
            None => work.await,
        }
    }

    async fn connect(&self) -> Result<UnixStream, HostError> {
        timeout(Duration::from_secs(5), UnixStream::connect(&self.socket))
            .await
            .map_err(|_| HostError::Adb("The adb server did not answer.".into()))?
            .map_err(|error| {
                HostError::Adb(format!("Could not reach the adb server: {}", error.kind()))
            })
    }

    /// Sends one request and reads OKAY, or the reason after FAIL.
    async fn request(stream: &mut UnixStream, payload: &str) -> Result<(), HostError> {
        if payload.len() > REQUEST_LIMIT {
            return Err(HostError::Adb("The adb request is too long.".into()));
        }
        stream
            .write_all(format!("{:04x}{payload}", payload.len()).as_bytes())
            .await?;
        let mut status = [0u8; 4];
        stream.read_exact(&mut status).await?;
        match &status {
            b"OKAY" => Ok(()),
            b"FAIL" => Err(HostError::Adb(
                read_length_prefixed(stream, 64 * 1024).await?,
            )),
            _ => Err(HostError::Adb(
                "The adb server answered something unexpected.".into(),
            )),
        }
    }

    /// A `host:` request that answers with one length-prefixed text.
    pub async fn host(&self, service: &str) -> Result<String, HostError> {
        let work = async {
            let mut stream = self.connect().await?;
            Self::request(&mut stream, service).await?;
            read_length_prefixed(&mut stream, 1024 * 1024).await
        };
        self.gated_run(async {
            timeout(Duration::from_secs(10), work)
                .await
                .map_err(|_| HostError::Adb(format!("The adb server did not answer {service}.")))?
        })
        .await
    }

    /// A `host:` request that answers OKAY and nothing else (`host:emulator:<port>` answers
    /// nothing at all).
    pub async fn host_command(&self, service: &str) -> Result<(), HostError> {
        let work = async {
            let mut stream = self.connect().await?;
            stream
                .write_all(format!("{:04x}{service}", service.len()).as_bytes())
                .await?;
            let mut status = [0u8; 4];
            match timeout(Duration::from_secs(2), stream.read_exact(&mut status)).await {
                Ok(Ok(_)) if &status == b"FAIL" => Err(HostError::Adb(
                    read_length_prefixed(&mut stream, 64 * 1024).await?,
                )),
                _ => Ok(()),
            }
        };
        self.gated_run(async {
            timeout(Duration::from_secs(10), work)
                .await
                .map_err(|_| HostError::Adb(format!("The adb server did not answer {service}.")))?
        })
        .await
    }

    /// Serial and state of each device the server knows.
    pub async fn devices(&self) -> Result<Vec<(String, String)>, HostError> {
        let text = self.host("host:devices").await?;
        Ok(text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                Some((fields.next()?.to_owned(), fields.next()?.to_owned()))
            })
            .collect())
    }

    /// A stream to `service` on the device `serial`. Use it inside [`Adb::gated_run`], the
    /// stream included.
    pub(crate) async fn open(&self, serial: &str, service: &str) -> Result<UnixStream, HostError> {
        let mut stream = self.connect().await?;
        Self::request(&mut stream, &format!("host:transport:{serial}")).await?;
        Self::request(&mut stream, service).await?;
        Ok(stream)
    }

    /// Runs `command` in the device's shell and returns its output, error output and status.
    pub async fn shell(
        &self,
        serial: &str,
        command: &str,
        limit: Duration,
    ) -> Result<ShellOutput, HostError> {
        let work = async {
            let mut stream = self
                .open(serial, &format!("shell,v2,raw:{command}"))
                .await?;
            // Nothing is typed into the command.
            write_packet(&mut stream, 3, &[]).await.ok();
            read_shell_packets(&mut stream, OUTPUT_LIMIT).await
        };
        self.gated_run(async {
            timeout(limit, work)
                .await
                .map_err(|_| HostError::TimedOut(short(command)))?
        })
        .await
    }

    /// Runs `command` with `exec:` (raw output) and returns what it printed.
    pub async fn exec(
        &self,
        serial: &str,
        command: &str,
        limit: Duration,
        max_bytes: usize,
    ) -> Result<Vec<u8>, HostError> {
        self.exec_with_input(serial, command, None::<&[u8]>, limit, max_bytes)
            .await
    }

    /// Runs `command` with `exec:`, sending `input` while it reads the reply: when the device
    /// refuses early, the caller gets its answer and not a broken pipe. `command` has to know how
    /// long the input is, because adb cannot tell it that the input ended.
    pub async fn exec_with_input(
        &self,
        serial: &str,
        command: &str,
        input: Option<impl AsyncRead + Unpin + Send>,
        limit: Duration,
        max_bytes: usize,
    ) -> Result<Vec<u8>, HostError> {
        let work = async {
            let stream = self.open(serial, &format!("exec:{command}")).await?;
            let (mut reader, mut writer) = stream.into_split();
            let send = async {
                if let Some(mut input) = input {
                    // A device that stops reading early answers through the reply below.
                    let _ = tokio::io::copy(&mut input, &mut writer).await;
                }
                // The write half stays open until the reply is read: the adb server takes its end
                // for the end of the whole stream and drops the reply.
                std::future::pending::<()>().await
            };
            tokio::select! {
                reply = read_to_end_bounded(&mut reader, max_bytes) => reply,
                _ = send => unreachable!("sending never ends by itself"),
            }
        };
        self.gated_run(async {
            timeout(limit, work)
                .await
                .map_err(|_| HostError::TimedOut(short(command)))?
        })
        .await
    }
}

/// The first words of a command, for a message that names it without its arguments.
fn short(command: &str) -> String {
    let words: Vec<&str> = command.split_whitespace().take(3).collect();
    format!("`{}` on the device", words.join(" "))
}

async fn read_length_prefixed(
    stream: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<String, HostError> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length).await?;
    let length = std::str::from_utf8(&length)
        .ok()
        .and_then(|text| usize::from_str_radix(text, 16).ok())
        .ok_or_else(|| HostError::Adb("The adb server sent a bad length.".into()))?;
    if length > max {
        return Err(HostError::Adb("The adb server's reply is too long.".into()));
    }
    let mut data = vec![0u8; length];
    stream.read_exact(&mut data).await?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

async fn write_packet(
    stream: &mut (impl AsyncWrite + Unpin),
    id: u8,
    data: &[u8],
) -> std::io::Result<()> {
    let mut packet = Vec::with_capacity(5 + data.len());
    packet.push(id);
    packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
    packet.extend_from_slice(data);
    stream.write_all(&packet).await
}

/// Reads shell protocol v2 packets (1 output, 2 error output, 3 exit status) until the end.
pub async fn read_shell_packets(
    stream: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<ShellOutput, HostError> {
    let mut result = ShellOutput::default();
    loop {
        let mut header = [0u8; 5];
        match stream.read_exact(&mut header).await {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(result),
            Err(error) => return Err(error.into()),
        }
        let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
        if length > max {
            return Err(HostError::Adb(
                "The device sent a packet larger than the host reads.".into(),
            ));
        }
        let mut data = vec![0u8; length];
        stream.read_exact(&mut data).await?;
        let target = match header[0] {
            1 => &mut result.stdout,
            2 => &mut result.stderr,
            3 => {
                result.status = data.first().map(|&status| i32::from(status));
                return Ok(result);
            }
            _ => continue,
        };
        if target.len() + data.len() > max {
            return Err(HostError::OutputTooLarge(max));
        }
        target.extend_from_slice(&data);
    }
}

async fn read_to_end_bounded(
    stream: &mut (impl AsyncRead + Unpin),
    max: usize,
) -> Result<Vec<u8>, HostError> {
    let mut data = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let count = match stream.read(&mut chunk).await {
            // Linux ends the stream this way, after everything that was said, when the other side
            // closed it without reading all of its input.
            Err(error)
                if error.kind() == std::io::ErrorKind::ConnectionReset && !data.is_empty() =>
            {
                0
            }
            other => other?,
        };
        if count == 0 {
            return Ok(data);
        }
        if data.len() + count > max {
            return Err(HostError::OutputTooLarge(max));
        }
        data.extend_from_slice(&chunk[..count]);
    }
}

/// The adb server the worker started, stopped when the worker stops it (or, after a crash, by
/// the next worker's recovery, through its marker).
#[derive(Debug)]
pub struct AdbServer {
    adb: Adb,
    child: Child,
    marker: Marker,
}

impl AdbServer {
    /// Starts `adb` (from the SDK's platform-tools) as a server of the worker's own, on the
    /// world's socket.
    pub async fn start(world: &World, program: &Path) -> Result<Self, HostError> {
        let socket = world.adb_socket();
        // `host:kill` leaves the socket file behind, and adb will not listen over it.
        match std::fs::remove_file(&socket) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let listen = format!("localfilesystem:{}", socket.display());
        let folder = program
            .parent()
            .ok_or_else(|| HostError::Setup("The adb program has no folder.".into()))?;
        let mut marker = Marker::new(MarkerKind::AdbServer, listen.clone(), folder);
        let (log, log_path) = world.new_log("adb")?;
        let errors = log.try_clone()?;
        world.write_marker(&marker)?;
        let mut command = Command::new(program);
        command
            .args(["-L", &listen, "server", "nodaemon"])
            .env_clear()
            .envs(private_environment(world))
            // USB, mDNS and the scan of the usual emulator ports stay off: the server knows only
            // what registers with it.
            .env("ADB_MDNS", "0")
            .env("ADB_MDNS_AUTO_CONNECT", "0")
            .env("ADB_USB", "0")
            .env("ADB_LIBUSB", "0")
            .env("ADB_LOCAL_TRANSPORT_MAX_PORT", "5553")
            .env("ADB_EMU", "0")
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(errors)
            // Its own process group: a Ctrl-C meant for the worker does not end the server
            // before the worker has let its lease go.
            .process_group(0)
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = world.remove_marker(&marker);
                return Err(HostError::Setup(format!("Could not start adb: {error}")));
            }
        };
        let pid = child.id().map(|pid| pid as i32).unwrap_or(0);
        if let Some(identity) = ProcessIdentity::of(pid)
            && marker.proves(&identity)
        {
            marker.process = Some(identity);
            if let Err(error) = world.write_marker(&marker) {
                let _ = child.kill().await;
                let _ = world.remove_marker(&marker);
                return Err(error);
            }
        }
        let adb = Adb::new(&socket);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                let _ = world.remove_marker(&marker);
                return Err(HostError::Setup(format!(
                    "adb stopped as it started ({status}): {}",
                    log_tail(&log_path)
                )));
            }
            if adb.host("host:version").await.is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                let _ = world.remove_marker(&marker);
                return Err(HostError::Setup(format!(
                    "adb did not start listening: {}",
                    log_tail(&log_path)
                )));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(Self { adb, child, marker })
    }

    pub fn client(&self) -> Adb {
        self.adb.clone()
    }

    /// Stops the server and forgets its marker once it is gone.
    pub async fn stop(mut self, world: &World) {
        let _ = self.adb.host_command("host:kill").await;
        if timeout(Duration::from_secs(5), self.child.wait())
            .await
            .is_err()
        {
            if let Some(identity) = self.marker.process.clone() {
                let _ = tokio::task::spawn_blocking(move || {
                    stop_process(&identity, Duration::from_secs(5))
                })
                .await;
            }
            let _ = self.child.kill().await;
        }
        let _ = std::fs::remove_file(world.adb_socket());
        let _ = world.remove_marker(&self.marker);
    }
}

/// The emulator announces itself to the adb server on this port. Nothing listens on port 1, and
/// no process of this user can (it is privileged), so the announcement reaches nobody; the worker
/// registers the emulator with its own server instead.
pub const NOWHERE_PORT: &str = "1";

/// The environment every process the worker starts gets, and nothing else from the worker's own:
/// HOME, the temporary folders and the Android user folders all inside the private folder.
pub fn private_environment(world: &World) -> Vec<(String, String)> {
    let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
    vec![
        ("HOME".into(), path(world.home())),
        ("TMPDIR".into(), path(world.tmp())),
        ("XDG_RUNTIME_DIR".into(), path(world.run())),
        ("ANDROID_USER_HOME".into(), path(world.user_home())),
        ("ANDROID_EMULATOR_HOME".into(), path(world.user_home())),
        ("ANDROID_AVD_HOME".into(), path(world.avd_home())),
        ("ANDROID_ADB_SERVER_PORT".into(), NOWHERE_PORT.into()),
        ("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ("LANG".into(), "C".into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    /// A server that takes one connection and goes through `script` on it: it reads what it
    /// expects, then answers. The client sends its next request only after the answer.
    async fn fake(folder: &Path, script: Vec<(Vec<u8>, Vec<u8>)>) -> PathBuf {
        let socket = folder.join("adb.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            for (expect, reply) in script {
                let mut seen = vec![0u8; expect.len()];
                socket.read_exact(&mut seen).await.unwrap();
                assert_eq!(
                    String::from_utf8_lossy(&seen),
                    String::from_utf8_lossy(&expect)
                );
                socket.write_all(&reply).await.unwrap();
            }
            // Keep reading so the client's writes never fail.
            let mut sink = vec![0u8; 1024];
            while socket.read(&mut sink).await.unwrap_or(0) > 0 {}
        });
        socket
    }

    fn packet(id: u8, data: &[u8]) -> Vec<u8> {
        let mut packet = vec![id];
        packet.extend_from_slice(&(data.len() as u32).to_le_bytes());
        packet.extend_from_slice(data);
        packet
    }

    #[tokio::test]
    async fn runs_a_shell_command_with_protocol_v2() {
        let folder = tempfile::tempdir().unwrap();
        let command = "shell,v2,raw:echo hi";
        let transport = b"001chost:transport:emulator-5601".to_vec();
        let shell = format!("{:04x}{command}", command.len()).into_bytes();
        let mut reply = b"OKAY".to_vec();
        reply.extend(packet(1, b"hi\n"));
        reply.extend(packet(2, b"warn"));
        reply.extend(packet(3, &[0]));
        let script = vec![(transport, b"OKAY".to_vec()), (shell, reply)];
        let socket = fake(folder.path(), script).await;
        let output = Adb::new(socket)
            .shell("emulator-5601", "echo hi", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(output.output(), "hi\n");
        assert_eq!(output.error_text(), "warn");
        assert!(output.succeeded());
    }

    #[tokio::test]
    async fn reports_the_servers_refusal() {
        let folder = tempfile::tempdir().unwrap();
        let mut reply = b"FAIL".to_vec();
        reply.extend(b"0010device not found");
        let socket = fake(
            folder.path(),
            vec![(b"001chost:transport:emulator-5601".to_vec(), reply)],
        )
        .await;
        let error = Adb::new(socket)
            .shell("emulator-5601", "true", Duration::from_secs(5))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "adb: device not found");
    }

    #[tokio::test]
    async fn an_ended_lease_sends_nothing() {
        let folder = tempfile::tempdir().unwrap();
        // Without the gate this request would reach the server and fail the fake's assertion.
        let socket = fake(folder.path(), vec![(b"never".to_vec(), Vec::new())]).await;
        let gate = Gate::new(None);
        let adb = Adb::new(socket).gated(gate.clone());
        gate.end();
        let error = adb
            .shell("emulator-5601", "true", Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(error, HostError::Ended));
    }

    #[tokio::test]
    async fn stops_reading_output_past_the_limit() {
        let mut stream =
            std::io::Cursor::new([packet(1, &[b'x'; 600]), packet(1, &[b'x'; 600])].concat());
        let error = read_shell_packets(&mut stream, 1000).await.unwrap_err();
        assert!(matches!(error, HostError::OutputTooLarge(1000)));
        let mut stream = std::io::Cursor::new(vec![b'x'; 2000]);
        assert!(matches!(
            read_to_end_bounded(&mut stream, 1000).await,
            Err(HostError::OutputTooLarge(1000))
        ));
    }

    #[tokio::test]
    async fn gives_up_on_a_command_that_does_not_end() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("adb.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"OKAYOKAY").await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let started = std::time::Instant::now();
        let error = Adb::new(socket)
            .shell("emulator-5601", "sleep 100", Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(error, HostError::TimedOut(_)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn an_early_refusal_is_read_while_the_input_is_still_sent() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("adb.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 4];
            socket.read_exact(&mut request).await.unwrap();
            let mut body = vec![
                0u8;
                usize::from_str_radix(std::str::from_utf8(&request).unwrap(), 16)
                    .unwrap()
            ];
            socket.read_exact(&mut body).await.unwrap();
            socket.write_all(b"OKAY").await.unwrap();
            socket.read_exact(&mut request).await.unwrap();
            let mut body = vec![
                0u8;
                usize::from_str_radix(std::str::from_utf8(&request).unwrap(), 16)
                    .unwrap()
            ];
            socket.read_exact(&mut body).await.unwrap();
            socket.write_all(b"OKAY").await.unwrap();
            // Reads 1 KiB of the upload, refuses and closes.
            let mut some = [0u8; 1024];
            socket.read_exact(&mut some).await.unwrap();
            socket
                .write_all(b"Failure [INSTALL_FAILED_INSUFFICIENT_STORAGE]\n")
                .await
                .unwrap();
        });
        // 64 MiB the device never reads.
        let input = std::io::Cursor::new(vec![0u8; 64 * 1024 * 1024]);
        let reply = Adb::new(socket)
            .exec_with_input(
                "emulator-5601",
                "cmd package install -S 67108864",
                Some(input),
                Duration::from_secs(10),
                4096,
            )
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&reply).contains("INSUFFICIENT_STORAGE"));
    }

    #[test]
    fn explains_a_failure() {
        let output = ShellOutput {
            stdout: b"Failure".to_vec(),
            stderr: Vec::new(),
            status: Some(1),
        };
        assert_eq!(output.failure_message(), "Failure");
        assert_eq!(
            ShellOutput {
                status: Some(2),
                ..Default::default()
            }
            .failure_message(),
            "exit status 2"
        );
    }
}
