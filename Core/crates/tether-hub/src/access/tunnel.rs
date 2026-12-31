//! A hub behind NAT, published through a server the team controls. The hub keeps an OpenSSH
//! reverse forward from `127.0.0.1:<remote_port>` on that server to a private socket of its own,
//! and the server's HTTPS proxy sends the public origin there. The hub starts and supervises
//! `ssh`, proves with a probe through the public address that the address reaches this hub, says
//! which side to fix when it does not, and stops `ssh` when it stops, even when it is killed.
//! `docs/fleet-access.md` describes the server's side.
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::Empty;
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::{TcpStream, UnixListener};
use tokio::process::{Child, ChildStderr, Command};
use tokio::sync::{Semaphore, watch};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsConnector;

use super::dns::executable;
use super::{Origin, Settings, certs, name, public, verifier};
use crate::fleet::{Shared, now};
use crate::http::Via;
use crate::journal::Event;
use crate::secrets::operator_file;
use crate::{log, serve_http};

#[cfg(test)]
mod tests;

/// The socket the forward ends at, inside the tunnel's folder. `ssh` runs in that folder and
/// names it relatively, which keeps the path short whatever the state folder's path is.
const SOCKET: &str = "hub.sock";
/// Prefix of the private folder each run of the hub makes for its tunnel.
const FOLDER: &str = "tunnel-";
const RANDOM_CHARS: usize = 6;
const DEFAULT_SSH: &str = "/usr/bin/ssh";
const MAX_SETTINGS: u64 = 16 * 1024;
const MAX_KEY: u64 = 64 * 1024;
const MAX_KNOWN_HOSTS: u64 = 256 * 1024;
const MAX_CA: u64 = 256 * 1024;
/// A Unix socket's path, with room for the terminating zero (macOS's limit).
const MAX_SOCKET_PATH: usize = 103;
/// The most of `ssh`'s last line that the hub's log gets.
const MAX_SAID: usize = 200;
/// The most of one line of `ssh`'s output the hub reads at a time.
const MAX_LINE: u64 = 4096;

const CONFIG: &str = "Check the tunnel settings file, given as an absolute path: a private (0600) JSON file of at most 16 KiB with host, user, identity_file, known_hosts_file and remote_port, and optionally port, ca_file and ssh. See docs/fleet-access.md.";
const NAMES: &str = "Give host in the tunnel settings as a plain host name or IP address, without a port (that is port), and user as a plain user name.";
const PATHS: &str = "Give every path in the tunnel settings as an absolute path without %, $, quotes, backslashes or control characters.";
const PORTS: &str = "Give port and remote_port in the tunnel settings as numbers from 1 to 65535.";
const KEY: &str = "Give identity_file as a private (0600) SSH key file that you own. Make a key for the tunnel alone with ssh-keygen -t ed25519 -N ''.";
const ENCRYPTED: &str = "The SSH key in identity_file has a passphrase or cannot be read, and the hub cannot type one. Make a key for the tunnel alone without a passphrase: ssh-keygen -t ed25519 -N ''.";
const KNOWN: &str = "Give known_hosts_file as a file only you can change that holds the server's host key, as ssh-keyscan prints it and you verified it.";
const CA: &str = "Give ca_file as the PEM certificate of the private CA that signs the server's HTTPS certificate, in a file only you can change.";
const SSH: &str = "Give ssh as the absolute path to a trusted OpenSSH client, such as /usr/bin/ssh, with ssh-keygen beside it.";
const OPTIONS: &str = "This ssh does not accept the tunnel's options. Use the system's OpenSSH client, version 8 or newer.";
const ORIGIN: &str =
    "The tunnel needs --public-origin https://… with the name the server's HTTPS proxy serves.";
const SOCKET_PATH: &str =
    "The state folder's path is too long for the tunnel's socket. Choose a shorter --state-dir.";
const STATE: &str = "Cannot make the tunnel's private folder in the state folder. Check its permissions and free space.";

// What the tunnel's status says is wrong, by the side to fix.
const KEY_REFUSED: &str = "The server refused the hub's SSH key. Add its public key (ssh-keygen -y -f identity_file) to the tunnel account's authorized_keys on the server.";
const HOST_KEY_CHANGED: &str = "The server's host key changed. If the server was rebuilt, verify its new key on the server and replace its line in known_hosts_file; until then the hub does not connect.";
const HOST_KEY_UNKNOWN: &str =
    "The server's host key is not in known_hosts_file. Add the key you verified on the server.";
const PORT_TAKEN: &str = "The server refused to listen on remote_port: another program or an old tunnel holds it, or permitlisten does not allow it. Free the port on the server, or match permitlisten.";
const UNREACHABLE: &str = "Cannot reach the SSH server. Check host and port in the tunnel settings, the server, and its firewall.";
const SSH_ENDED: &str =
    "The SSH connection to the server ended. The hub connects again; its log has ssh's last line.";
const SSH_START: &str = "Cannot start ssh. Check the ssh setting in the tunnel settings.";
const WRONG_HUB: &str = "Another hub answers at the public address. Check the name's DNS record and that the server's HTTPS proxy sends it to this tunnel.";
const PRIVATE_CA: &str =
    "For a private CA, give its certificate as ca_file in the tunnel settings.";
const ANSWER_LOST: &str = "The public address reaches this hub through the tunnel, but the hub's answer does not come back. Check that the server's HTTPS proxy passes the hub's answers on with their headers.";
const DIRECT: &str = "From this machine the public address leads straight to this hub (its --https listener, or a local DNS record), so the way through the tunnel's server cannot be checked from here. ssh is running; check the public address from outside the network.";

/// The `ssh` options besides the names and files, each checked against `ssh -G` and the manual.
/// `ClearAllForwardings` is left out: it would drop the forward itself.
const SSH_OPTIONS: [&str; 15] = [
    "BatchMode=yes",
    "IdentitiesOnly=yes",
    "ExitOnForwardFailure=yes",
    "StrictHostKeyChecking=yes",
    "GlobalKnownHostsFile=/dev/null",
    "UpdateHostKeys=no",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
    "ConnectTimeout=15",
    "ControlMaster=no",
    "ControlPath=none",
    "ForwardAgent=no",
    "ForwardX11=no",
    "PermitLocalCommand=no",
    "Tunnel=no",
];

/// Runs `ssh` in a process group of its own and ends the whole group when the hub closes the
/// pipe on its standard input, which the system does when the hub ends, however it ends. Exits
/// with `ssh`'s status when `ssh` ends first. A background list reads `/dev/null` unless it is
/// redirected, hence the copy of standard input on 3. Only `ssh` writes to standard error: the
/// shell's own notices go nowhere.
const WRAPPER: &str = r#"ssh="$1"
shift
exec 3<&0
"$ssh" "$@" </dev/null 3<&- &
pid=$!
exec 2>/dev/null
(cat <&3 >/dev/null; kill -TERM 0) &
exec 3<&-
wait "$pid"
status=$?
trap '' TERM
kill -TERM 0
exit "$status""#;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    user: String,
    identity_file: PathBuf,
    known_hosts_file: PathBuf,
    remote_port: u16,
    ca_file: Option<PathBuf>,
    ssh: Option<PathBuf>,
}

fn default_port() -> u16 {
    22
}

/// How often things happen. Tests shorten them.
#[derive(Clone, Copy, Debug)]
struct Timing {
    /// From starting `ssh` to the first probe.
    first_probe: Duration,
    /// Between probes until the tunnel is up.
    retry: Duration,
    /// Between probes while it is up.
    steady: Duration,
    /// The first and the longest wait before starting `ssh` again.
    min_backoff: Duration,
    max_backoff: Duration,
    /// How long one probe may take.
    probe: Duration,
    /// How long `ssh` runs before the hub takes it for connected without a proof through the
    /// tunnel. It gives up connecting sooner (`ConnectTimeout`).
    settled: Duration,
}

const TIMING: Timing = Timing {
    first_probe: Duration::from_secs(2),
    retry: Duration::from_secs(5),
    steady: Duration::from_secs(60),
    min_backoff: Duration::from_secs(1),
    max_backoff: Duration::from_secs(60),
    probe: Duration::from_secs(15),
    settled: Duration::from_secs(20),
};

/// Checked tunnel settings.
#[derive(Clone, Debug)]
pub(crate) struct Tunnel {
    host: String,
    port: u16,
    user: String,
    identity: PathBuf,
    known_hosts: PathBuf,
    remote_port: u16,
    ca: Option<Vec<u8>>,
    ssh: PathBuf,
    keygen: PathBuf,
    origin: Origin,
    timing: Timing,
    /// Where the probe connects instead of the public name's addresses, for tests.
    probe_addresses: Vec<SocketAddr>,
}

fn plain_name(text: &str, extra: &[u8], limit: usize) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && !text.starts_with('-')
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

/// A host name or an IP address. Only an IPv6 address has colons: `ssh` would take
/// `edge.example.com:22` for a name.
fn plain_host(text: &str) -> bool {
    plain_name(text, b".-", 253) || text.parse::<std::net::Ipv6Addr>().is_ok()
}

/// A path as an option's value. Quoted, `ssh` reads spaces, `#` and `'` in it as written.
fn path_option(option: &str, path: &Path) -> OsString {
    let mut value = OsString::from(format!("{option}=\""));
    value.push(path);
    value.push("\"");
    value
}

/// An absolute path that `ssh` reads as written inside double quotes, where it still expands
/// `%` tokens and `$` variables.
fn plain_path(path: &Path) -> bool {
    path.is_absolute()
        && path.to_str().is_some_and(|text| {
            !text
                .chars()
                .any(|c| matches!(c, '%' | '$' | '"' | '\\') || c.is_control())
        })
}

impl Tunnel {
    fn read(path: &Path, origin: Origin) -> Result<Self, &'static str> {
        let file: File =
            serde_json::from_slice(&operator_file(path, true, MAX_SETTINGS).ok_or(CONFIG)?)
                .map_err(|_| CONFIG)?;
        if !plain_host(&file.host) || !plain_name(&file.user, b"._-", 64) {
            return Err(NAMES);
        }
        if file.port == 0 || file.remote_port == 0 {
            return Err(PORTS);
        }
        let paths = [&file.identity_file, &file.known_hosts_file]
            .into_iter()
            .chain(&file.ca_file)
            .chain(&file.ssh);
        if !paths.into_iter().all(|path| plain_path(path)) {
            return Err(PATHS);
        }
        operator_file(&file.identity_file, true, MAX_KEY).ok_or(KEY)?;
        let known = operator_file(&file.known_hosts_file, false, MAX_KNOWN_HOSTS).ok_or(KNOWN)?;
        if known.trim_ascii().is_empty() {
            return Err(KNOWN);
        }
        let ca = file
            .ca_file
            .as_deref()
            .map(|path| {
                let data = operator_file(path, false, MAX_CA).ok_or(CA)?;
                certs(&data).map_err(|_| CA)?;
                Ok::<_, &'static str>(data)
            })
            .transpose()?;
        let ssh = executable(file.ssh.as_deref().unwrap_or(Path::new(DEFAULT_SSH))).ok_or(SSH)?;
        let keygen = ssh
            .parent()
            .and_then(|folder| executable(&folder.join("ssh-keygen")))
            .ok_or(SSH)?;
        if !origin.secure {
            return Err(ORIGIN);
        }
        Ok(Self {
            host: file.host,
            port: file.port,
            user: file.user,
            identity: file.identity_file,
            known_hosts: file.known_hosts_file,
            remote_port: file.remote_port,
            ca,
            ssh,
            keygen,
            origin,
            timing: TIMING,
            probe_addresses: Vec::new(),
        })
    }

    /// The server, as status shows it.
    fn server(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// `ssh`'s arguments: no configuration file, no agent, no shell, only this key and these
    /// known hosts, and the forward from the server's loopback to the socket in its folder.
    fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![
            "-F".into(),
            "none".into(),
            "-N".into(),
            "-T".into(),
            "-l".into(),
            (&self.user).into(),
            "-p".into(),
            self.port.to_string().into(),
        ];
        for option in SSH_OPTIONS {
            arguments.push("-o".into());
            arguments.push(option.into());
        }
        // Not `-i`: when that file is missing, `ssh` offers the account's own default keys instead.
        for (option, path) in [
            ("IdentityFile", &self.identity),
            ("UserKnownHostsFile", &self.known_hosts),
        ] {
            arguments.push("-o".into());
            arguments.push(path_option(option, path));
        }
        arguments.push("-R".into());
        arguments.push(format!("127.0.0.1:{}:./{SOCKET}", self.remote_port).into());
        arguments.push((&self.host).into());
        arguments
    }

    fn command(&self, program: &Path, folder: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", folder)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }

    /// Checks offline what only the programs can: that the key has no passphrase, and that this
    /// `ssh` takes the options and reads them as meant. Nothing connects anywhere.
    async fn verify(&self, folder: &Path) -> Result<(), &'static str> {
        let mut keygen = self.command(&self.keygen, folder);
        keygen
            .arg("-y")
            .arg("-P")
            .arg("")
            .arg("-f")
            .arg(&self.identity);
        let status = timeout(Duration::from_secs(8), keygen.status())
            .await
            .map_err(|_| ENCRYPTED)?
            .map_err(|_| SSH)?;
        if !status.success() {
            return Err(ENCRYPTED);
        }
        let mut ssh = self.command(&self.ssh, folder);
        ssh.arg("-G").args(self.arguments()).stdout(Stdio::piped());
        let output = timeout(Duration::from_secs(8), ssh.output())
            .await
            .map_err(|_| OPTIONS)?
            .map_err(|_| SSH)?;
        let text = String::from_utf8_lossy(&output.stdout);
        let forward = format!("remoteforward [127.0.0.1]:{} ./{SOCKET}", self.remote_port);
        let identity = format!("identityfile {}", self.identity.display());
        let known = format!("userknownhostsfile {}", self.known_hosts.display());
        let expected = [
            forward.as_str(),
            identity.as_str(),
            known.as_str(),
            "batchmode yes",
            "identitiesonly yes",
            "exitonforwardfailure yes",
            "stricthostkeychecking true",
            "globalknownhostsfile /dev/null",
            "forwardagent no",
            "permitlocalcommand no",
            "clearallforwardings no",
        ];
        if !output.status.success() || !expected.iter().all(|line| text.lines().any(|l| l == *line))
        {
            return Err(OPTIONS);
        }
        Ok(())
    }

    /// Makes this run's private folder and binds the socket the forward ends at. Folders an
    /// earlier run left are removed first: the status socket already keeps a second hub off
    /// this state folder.
    pub(crate) fn bind(self, state: &Path) -> Result<Bound, String> {
        check_socket_path(state)?;
        if let Ok(entries) = fs::read_dir(state) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(FOLDER)
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    let socket = entry.path().join(SOCKET);
                    if let Ok(Some(stale)) = crate::status::stale_socket(&socket)
                        && stale.remove().is_ok()
                    {
                        let _ = fs::remove_dir(entry.path());
                    }
                }
            }
        }
        let mut folder = Folder(
            tempfile::Builder::new()
                .prefix(FOLDER)
                .rand_bytes(RANDOM_CHARS)
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(state)
                .map_err(|_| STATE)?
                .keep(),
            None,
        );
        let socket = folder.0.join(SOCKET);
        if socket.as_os_str().len() > MAX_SOCKET_PATH {
            return Err(SOCKET_PATH.into());
        }
        let listener = UnixListener::bind(&socket).map_err(|_| STATE)?;
        folder.1 = Some(crate::SocketFile::bound(&socket).map_err(|_| STATE)?);
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).map_err(|_| STATE)?;
        let status = watch::channel(json!({
            "server": self.server(),
            "remote_port": self.remote_port,
            "state": "starting",
            "since": now(),
            "problem": null,
        }))
        .0;
        Ok(Bound {
            tunnel: self,
            folder,
            listener,
            status,
            sightings: Arc::default(),
        })
    }
}

fn private_work() -> Result<tempfile::TempDir, &'static str> {
    tempfile::Builder::new()
        .prefix("tether-hub-tunnel-check-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| STATE)
}

fn origin(settings: &Settings) -> Result<Origin, &'static str> {
    public(settings).map_err(|_| ORIGIN)
}

/// The temporary folder uses an absolute path even for a relative --state-dir.
/// Include its random suffix without creating a folder or binding a socket.
fn check_socket_path(state: &Path) -> Result<(), &'static str> {
    let folder = format!("{FOLDER}{}", "x".repeat(RANDOM_CHARS));
    let mut socket = state.join(folder).join(SOCKET);
    if !socket.is_absolute() {
        socket = std::env::current_dir().map_err(|_| STATE)?.join(socket);
    }
    if socket.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(SOCKET_PATH);
    }
    Ok(())
}

fn checked_tunnel(file: &Path, settings: &Settings) -> Result<Tunnel, &'static str> {
    let tunnel = Tunnel::read(file, origin(settings)?)?;
    // The setup prompt can check the file before a state folder is chosen.
    if let Some(state) = settings.state_dir.as_deref() {
        check_socket_path(state)?;
    }
    Ok(tunnel)
}

/// `access tunnel-check`: the settings, the files and the programs, checked without connecting.
pub(crate) async fn check(
    file: &Path,
    settings: &Settings,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let tunnel = checked_tunnel(file, settings)?;
    let work = private_work()?;
    tunnel.verify(work.path()).await?;
    if json {
        writeln!(
            out,
            "{}",
            json!({"server": tunnel.server(), "remote_port": tunnel.remote_port,
                "ready": true, "offline": true})
        )
    } else {
        writeln!(
            out,
            "The tunnel settings are ready for {}, forwarding its 127.0.0.1:{} to this hub. No connection was made.",
            tunnel.server(),
            tunnel.remote_port
        )
    }
    .map_err(|e| e.to_string())
}

/// The files that `--tunnel` names, read as `serve` reads them; no program runs. For `config check`.
pub(crate) fn check_files(settings: &Settings) -> Result<(), String> {
    if let Some(file) = settings.get("tunnel") {
        checked_tunnel(Path::new(file), settings)?;
    }
    Ok(())
}

/// The tunnel for `serve`, checked as `tunnel-check` checks it, or None without `--tunnel`.
pub(crate) async fn prepare(settings: &Settings) -> Result<Option<Tunnel>, String> {
    let Some(file) = settings.get("tunnel") else {
        return Ok(None);
    };
    let tunnel = checked_tunnel(Path::new(file), settings)?;
    let work = private_work()?;
    tunnel.verify(work.path()).await?;
    Ok(Some(tunnel))
}

/// This run's private folder, removed when the tunnel stops.
struct Folder(PathBuf, Option<crate::SocketFile>);

impl Drop for Folder {
    fn drop(&mut self) {
        // Only the socket belongs to this run. Preserve any other contents.
        drop(self.1.take());
        let _ = fs::remove_dir(&self.0);
    }
}

/// Where this hub was sent the current probe: through the tunnel, which proves that the public
/// address reaches this hub rather than another one, or on one of its other listeners, which
/// proves only that this machine reaches the hub without the server.
#[derive(Default, Debug)]
pub(crate) struct Sightings(Mutex<Sighted>);

#[derive(Default, Debug, Clone, Copy, PartialEq)]
struct Seen {
    tunnel: bool,
    direct: bool,
}

#[derive(Default, Debug)]
struct Sighted {
    nonce: String,
    seen: Seen,
}

impl Sightings {
    fn arm(&self, nonce: &str) {
        *self.0.lock().expect("sightings") = Sighted {
            nonce: nonce.to_owned(),
            seen: Seen::default(),
        };
    }

    /// Notes the query of a `/healthz` that came through the tunnel or another listener.
    pub(crate) fn saw(&self, query: Option<&str>, tunnel: bool) {
        let mut expected = self.0.lock().expect("sightings");
        if !expected.nonce.is_empty() && query == Some(expected.nonce.as_str()) {
            if tunnel {
                expected.seen.tunnel = true;
            } else {
                expected.seen.direct = true;
            }
        }
    }

    fn seen(&self) -> Seen {
        self.0.lock().expect("sightings").seen
    }
}

/// What a probe that reached this hub proved.
#[derive(Debug, PartialEq)]
enum Reached {
    /// The public address leads through the tunnel to this hub.
    Tunnel,
    /// The public address leads from this machine to this hub without the tunnel.
    Direct,
}

/// A tunnel with its folder and socket, ready to serve.
pub(crate) struct Bound {
    tunnel: Tunnel,
    folder: Folder,
    listener: UnixListener,
    status: watch::Sender<Value>,
    sightings: Arc<Sightings>,
}

impl Bound {
    pub(crate) fn status(&self) -> watch::Receiver<Value> {
        self.status.subscribe()
    }

    /// Serves what comes through the tunnel and keeps `ssh` running, until the hub shuts down.
    pub(crate) async fn serve(self, shared: Arc<Shared>, slots: Arc<Semaphore>) {
        let Bound {
            tunnel,
            folder,
            listener,
            status,
            sightings,
        } = self;
        let report = Report {
            status,
            server: tunnel.server(),
            state: "starting",
            since: now(),
            problem: None,
            shared: shared.clone(),
            logged: None,
            announced: false,
        };
        let _ = shared.tunnel_sightings.set(sightings.clone());
        tokio::join!(
            accept(shared.clone(), listener, slots),
            supervise(&tunnel, &folder.0, report, &sightings, &shared),
        );
        drop(folder);
    }
}

async fn accept(shared: Arc<Shared>, listener: UnixListener, slots: Arc<Semaphore>) {
    // SAFETY: geteuid has no preconditions and cannot fail.
    let owner = unsafe { libc::geteuid() };
    loop {
        let stream = tokio::select! {
            () = shared.shutdown.cancelled() => return,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(_) => {
                    sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        // The folder keeps others out; this keeps out anyone it lets through. `ssh` runs as
        // the hub's own user.
        if stream.peer_cred().map(|peer| peer.uid()).ok() != Some(owner) {
            continue;
        }
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        tokio::spawn(serve_http(
            shared.clone(),
            Arc::new(permit),
            stream,
            Via::Tunnel,
        ));
    }
}

/// The tunnel's state as status shows it, and the hub's log and journal lines when it changes.
struct Report {
    status: watch::Sender<Value>,
    server: String,
    state: &'static str,
    since: i64,
    problem: Option<String>,
    shared: Arc<Shared>,
    /// The state and problem the hub's log last said.
    logged: Option<(&'static str, Option<String>)>,
    /// Whether the journal last said the tunnel connected.
    announced: bool,
}

impl Report {
    fn set(&mut self, state: &'static str, problem: Option<String>, said: Option<&str>) {
        if state == self.state && problem == self.problem {
            return;
        }
        if state != self.state {
            // Trying again while it does not work is the same outage.
            let out = |state| matches!(state, "starting" | "down");
            if !(self.problem.is_some() && out(self.state) && out(state)) {
                self.since = now();
            }
            // Unchecked is neither: ssh runs, only the way through cannot be seen from here.
            let event = match state {
                "up" if !self.announced => Some(Event::TunnelConnected),
                "starting" | "down" if self.announced => Some(Event::TunnelLost),
                _ => None,
            };
            self.announced = match state {
                "up" => true,
                "unchecked" => self.announced,
                _ => false,
            };
            if let Some(event) = event {
                self.shared.notices.events.record(event, None);
            }
        }
        // Starting again after a failure with the same cause, and failing again with it, is no
        // news.
        let quiet = state == "starting" && problem.is_some() && problem == self.problem
            || self
                .logged
                .as_ref()
                .is_some_and(|(said, cause)| *said == state && *cause == problem);
        let server = &self.server;
        let line = match (state, &problem) {
            ("up", _) => format!("the tunnel through {server} is up and reaches this hub"),
            ("unchecked", Some(problem)) => {
                format!("the tunnel through {server} cannot be checked from here. {problem}")
            }
            (_, None) => format!("starting the tunnel through {server}"),
            (state, Some(problem)) => {
                let state = if state == "down" {
                    "down"
                } else {
                    "not up yet"
                };
                match said {
                    Some(said) => format!(
                        "the tunnel through {server} is {state}. {problem} ssh said: {said}"
                    ),
                    None => format!("the tunnel through {server} is {state}. {problem}"),
                }
            }
        };
        if !quiet {
            log(&line);
            self.logged = Some((state, problem.clone()));
        }
        self.state = state;
        self.problem = problem;
        self.status.send_modify(|value| {
            value["state"] = json!(state);
            value["since"] = json!(self.since);
            value["problem"] = json!(self.problem);
        });
    }
}

/// Keeps `ssh` running with backoff, and probes while it runs, until the hub shuts down.
async fn supervise(
    tunnel: &Tunnel,
    folder: &Path,
    mut report: Report,
    sightings: &Sightings,
    shared: &Shared,
) {
    let timing = tunnel.timing;
    let mut delay = timing.min_backoff;
    loop {
        let problem = report.problem.clone();
        report.set("starting", problem, None);
        match Process::start(tunnel, folder) {
            Err(()) => report.set("down", Some(SSH_START.into()), None),
            Ok(mut process) => {
                // Only the hub's shutdown ends the supervision. `ssh` ending, or the hub failing to
                // wait for it, starts it again.
                let waited = tokio::select! {
                    status = process.child.wait() => Some(status.is_ok()),
                    () = probe_loop(tunnel, sightings, &mut report, &mut delay) => Some(false),
                    () = shared.shutdown.cancelled() => None,
                };
                if waited.is_none() || shared.shutdown.is_cancelled() {
                    process.stop().await;
                    return;
                }
                let said = process.said().await;
                if waited == Some(false) {
                    process.stop().await;
                }
                let problem = said.problem.map_or(SSH_ENDED, |(_, problem)| problem);
                report.set("down", Some(problem.into()), said.last.as_deref());
            }
        }
        tokio::select! {
            () = sleep(delay) => {}
            () = shared.shutdown.cancelled() => return,
        }
        delay = (delay * 2).min(timing.max_backoff);
    }
}

/// Probes the public address while `ssh` runs: often until the tunnel is up, then now and then.
async fn probe_loop(
    tunnel: &Tunnel,
    sightings: &Sightings,
    report: &mut Report,
    delay: &mut Duration,
) {
    let started = tokio::time::Instant::now();
    let mut wait = tunnel.timing.first_probe;
    // Whether the last probe failed after the tunnel was up.
    let mut missed = false;
    loop {
        sleep(wait).await;
        match probe(tunnel, sightings).await {
            Ok(Reached::Tunnel) => {
                missed = false;
                report.set("up", None, None);
                *delay = tunnel.timing.min_backoff;
                wait = tunnel.timing.steady;
            }
            // The probe did not need `ssh`, which may still be trying to connect.
            Ok(Reached::Direct) if started.elapsed() < tunnel.timing.settled => {
                wait = tunnel.timing.retry;
            }
            Ok(Reached::Direct) => {
                missed = false;
                report.set("unchecked", Some(DIRECT.into()), None);
                *delay = tunnel.timing.min_backoff;
                wait = tunnel.timing.steady;
            }
            Err(problem) => {
                wait = tunnel.timing.retry;
                // One lost probe is not a lost tunnel: the server's proxy may be reloading, or a
                // packet was lost. The next one, soon, decides.
                if matches!(report.state, "up" | "unchecked") && !missed {
                    missed = true;
                    continue;
                }
                let state = if report.state == "starting" {
                    "starting"
                } else {
                    "down"
                };
                report.set(state, Some(problem), None);
            }
        }
    }
}

/// Requests `/healthz?<nonce>` at each of the public origin's addresses in turn, each within its
/// share of the time left. The tunnel is up when an answer comes from a hub and this hub's tunnel
/// socket saw the nonce of that request.
async fn probe(tunnel: &Tunnel, sightings: &Sightings) -> Result<Reached, String> {
    let origin = &tunnel.origin;
    let edge = edge_problem(tunnel);
    let deadline = tokio::time::Instant::now() + tunnel.timing.probe;
    let addresses = if tunnel.probe_addresses.is_empty() {
        let lookup = tokio::net::lookup_host((origin.host.trim_matches(['[', ']']), origin.port));
        match tokio::time::timeout_at(deadline, lookup).await {
            Ok(Ok(addresses)) => addresses.collect(),
            _ => Vec::new(),
        }
    } else {
        tunnel.probe_addresses.clone()
    };
    if addresses.is_empty() {
        return Err(format!(
            "Cannot look up {}. Check this machine's network, and that the name's DNS record points at the tunnel's server.",
            origin.host
        ));
    }
    // A public name often has an address this machine cannot reach, such as an IPv6 one: that
    // address failing says nothing while another one works.
    let mut problem: Option<String> = None;
    let mut direct = false;
    let count = addresses.len();
    for (index, address) in addresses.into_iter().enumerate() {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        let share = left / u32::try_from(count - index).unwrap_or(u32::MAX);
        let nonce = crate::secrets::random_secret()[..22].to_owned();
        sightings.arm(&nonce);
        let answer = timeout(share, exchange(tunnel, address, &nonce))
            .await
            .unwrap_or_else(|_| Err(edge.clone()));
        let seen = sightings.seen();
        let answer = match answer {
            Ok(()) if seen.tunnel => return Ok(Reached::Tunnel),
            Ok(()) if seen.direct => {
                direct = true;
                continue;
            }
            // A hub answered, but this one was not asked.
            Ok(()) => WRONG_HUB.to_owned(),
            Err(_) if seen.tunnel => ANSWER_LOST.to_owned(),
            Err(answer) => answer,
        };
        // A certificate's or a hub's problem names the cause; the edge's is the general one.
        if problem.as_ref().is_none_or(|problem| *problem == edge) {
            problem = Some(answer);
        }
    }
    if direct {
        return Ok(Reached::Direct);
    }
    Err(problem.unwrap_or(edge))
}

/// The problem when the public address does not lead to a hub.
fn edge_problem(tunnel: &Tunnel) -> String {
    format!(
        "The public address does not reach the tunnel. Check that the server's HTTPS proxy serves {} and sends it to 127.0.0.1:{}.",
        tunnel.origin.serialized(),
        tunnel.remote_port
    )
}

/// One probe request to one of the public origin's addresses. Succeeds when a hub answers; the
/// sightings say which.
async fn exchange(tunnel: &Tunnel, address: SocketAddr, nonce: &str) -> Result<(), String> {
    let origin = &tunnel.origin;
    let edge = edge_problem(tunnel);
    let stream = TcpStream::connect(address)
        .await
        .map_err(|_| edge.clone())?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| edge.clone())?
        .dangerous()
        .with_custom_certificate_verifier(verifier(tunnel.ca.as_deref()).map_err(String::from)?)
        .with_no_client_auth();
    let secure = TlsConnector::from(Arc::new(config))
        .connect(name(origin).map_err(String::from)?, stream)
        .await
        .map_err(|error| {
            let host = origin.host.as_str();
            match tether_hub_link::tls::CertificateProblem::of(&error) {
                Some(problem @ tether_hub_link::tls::CertificateProblem::UntrustedIssuer) => {
                    format!("{} {PRIVATE_CA}", problem.explain(host))
                }
                Some(problem) => problem.explain(host),
                None => edge.clone(),
            }
        })?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(secure))
        .await
        .map_err(|_| edge.clone())?;
    let connection = tokio::spawn(connection);
    let authority = if origin.port == 443 {
        origin.host.clone()
    } else {
        format!("{}:{}", origin.host, origin.port)
    };
    let request = hyper::Request::get(format!("/healthz?{nonce}"))
        .header(hyper::header::HOST, authority)
        .body(Empty::<Bytes>::new())
        .map_err(|_| edge.clone())?;
    let response = sender.send_request(request).await;
    connection.abort();
    let response = response.map_err(|_| edge.clone())?;
    let hub = response
        .headers()
        .get(tether_hub_link::health::HUB_HEADER)
        .is_some_and(|value| value == "ok");
    if !response.status().is_success() || !hub {
        return Err(edge);
    }
    Ok(())
}

/// What `ssh` said: its last printable line, for the hub's log, and the problem the lines name.
#[derive(Default, Debug)]
struct Said {
    last: Option<String>,
    /// The problem, with its rank: a specific cause wins over a general one.
    problem: Option<(u8, &'static str)>,
}

impl Said {
    fn note(&mut self, line: &[u8]) {
        let text: String = String::from_utf8_lossy(line)
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .collect();
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let found = if text.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
            || text.contains("Host key for") && text.contains("has changed")
        {
            Some((4, HOST_KEY_CHANGED))
        } else if text.contains("remote port forwarding failed") {
            Some((4, PORT_TAKEN))
        } else if text.contains("Permission denied") {
            Some((3, KEY_REFUSED))
        } else if text.contains("host key is known")
            || text.contains("Host key verification failed")
        {
            Some((2, HOST_KEY_UNKNOWN))
        } else if [
            "Connection refused",
            "timed out",
            "Could not resolve hostname",
            "No route to host",
            "Network is unreachable",
        ]
        .iter()
        .any(|cause| text.contains(cause))
        {
            Some((1, UNREACHABLE))
        } else {
            None
        };
        if let Some(found) = found
            && self.problem.is_none_or(|(rank, _)| found.0 > rank)
        {
            self.problem = Some(found);
        }
        self.last = Some(text.chars().take(MAX_SAID).collect());
    }
}

async fn listen(stderr: ChildStderr) -> Said {
    let mut reader = BufReader::new(stderr);
    let mut said = Said::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .await
        {
            Ok(0) | Err(_) => return said,
            Ok(_) => said.note(&line),
        }
    }
}

/// One run of `ssh` under its wrapper.
struct Process {
    child: Child,
    /// The pipe whose end makes the wrapper end `ssh`. Kept apart from `child`, whose `wait`
    /// would close it.
    pipe: Option<tokio::process::ChildStdin>,
    group: Option<i32>,
    said: Option<tokio::task::JoinHandle<Said>>,
}

impl Process {
    fn start(tunnel: &Tunnel, folder: &Path) -> Result<Self, ()> {
        let mut command = tunnel.command(Path::new("/bin/sh"), folder);
        command
            .arg("-c")
            .arg(WRAPPER)
            .arg("tether-hub-tunnel")
            .arg(&tunnel.ssh)
            .args(tunnel.arguments())
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().map_err(drop)?;
        let group = child.id().and_then(|id| i32::try_from(id).ok());
        let said = child
            .stderr
            .take()
            .map(|stderr| tokio::spawn(listen(stderr)));
        let pipe = child.stdin.take();
        Ok(Self {
            child,
            pipe,
            group,
            said,
        })
    }

    async fn said(&mut self) -> Said {
        let Some(task) = self.said.take() else {
            return Said::default();
        };
        timeout(Duration::from_secs(2), task)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    /// Ends the group: closing standard input makes the wrapper end it, and a signal follows for
    /// a wrapper that does not.
    async fn stop(mut self) {
        drop(self.pipe.take());
        self.signal(libc::SIGTERM);
        if timeout(Duration::from_secs(3), self.child.wait())
            .await
            .is_err()
        {
            self.signal(libc::SIGKILL);
            let _ = self.child.wait().await;
        }
        if let Some(task) = self.said.take() {
            task.abort();
        }
    }

    fn signal(&self, signal: i32) {
        if let Some(group) = self.group {
            // SAFETY: killpg has no memory preconditions; the group is the wrapper's own, whose
            // leader is this child and is not reaped yet when this is called.
            unsafe {
                libc::killpg(group, signal);
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.signal(libc::SIGTERM);
        }
    }
}
