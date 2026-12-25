//! A small JSON file next to the socket that says whether the app's MCP server is on.
//!
//! The stdio helper reads it when it cannot connect, to tell "the app is not running" (launch
//! it and wait) from "the app is running but the user turned the server off" (fail at once
//! with a sentence the agent can relay) and "the app is starting the server" (keep waiting).

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerSwitch {
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerState {
    /// The process hosting the server.
    pub pid: i32,
    /// That process's start time (seconds since 1970), so a reused pid is not mistaken for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    pub server: ServerSwitch,
    /// With `On`: the socket is not open yet, because the host is still getting ready. A reader
    /// from before this field sees `On` and waits too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starting: bool,
}

impl ServerState {
    /// This process, with the server on or off.
    pub fn current(server: ServerSwitch) -> Self {
        let pid = std::process::id() as i32;
        Self {
            pid,
            process_started: process_start_time(pid),
            server,
            starting: false,
        }
    }

    /// This process, on its way to opening its socket.
    pub fn starting() -> Self {
        Self {
            starting: true,
            ..Self::current(ServerSwitch::On)
        }
    }

    /// Whether the process that wrote the file is still the one running under its pid.
    pub fn process_is_alive(&self) -> bool {
        if self.pid <= 0 {
            return false;
        }
        // SAFETY: kill with signal 0 only checks that the process exists.
        let exists = unsafe { libc::kill(self.pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        match (self.process_started, process_start_time(self.pid)) {
            (Some(recorded), Some(actual)) => recorded == actual,
            _ => true,
        }
    }
}

/// `<socket>.state`, e.g. `mcp.sock.state`.
pub fn state_path(socket: &Path) -> PathBuf {
    let mut name = socket
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".state");
    socket.with_file_name(name)
}

/// `<socket>.agents-only`: written by a host that takes no local commands, so that whoever asks
/// there hears why instead of finding nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalUseOff {
    pub pid: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started: Option<u64>,
    /// The hub's origin, never a token or a path.
    pub hub: String,
}

/// The longest hub origin that is shown.
const MAX_HUB: usize = 256;

pub fn local_use_off_path(socket: &Path) -> PathBuf {
    let mut name = socket
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".agents-only");
    socket.with_file_name(name)
}

/// The sentence a command gets on a Mac that lends its devices to the hub at `hub`.
pub fn local_use_off_sentence(hub: &str) -> String {
    format!("{LOCAL_USE_OFF} Ask for a device through {hub}.")
}

/// How [`local_use_off_sentence`] begins.
pub const LOCAL_USE_OFF: &str =
    "This Mac lends its devices to a fleet and takes no local commands.";

/// The scheme, host and port of `address`: what may be told about a hub.
fn origin_only(address: &str) -> String {
    let (scheme, rest) = address.split_once("://").unwrap_or(("https", address));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let mut origin = format!("{scheme}://{host}");
    origin.retain(|c| !c.is_control() && !c.is_whitespace());
    while origin.len() > MAX_HUB {
        origin.pop();
    }
    origin
}

/// Writes the note for this process. `hub` is reduced to its origin.
pub fn write_local_use_off(socket: &Path, hub: &str) -> std::io::Result<()> {
    let pid = std::process::id() as i32;
    let note = LocalUseOff {
        pid,
        process_started: process_start_time(pid),
        hub: origin_only(hub),
    };
    let path = local_use_off_path(socket);
    let json = serde_json::to_vec(&note).map_err(std::io::Error::other)?;
    replace(&path, &json)
}

/// Removes the note, if this process wrote it.
pub fn clear_local_use_off(socket: &Path) {
    let path = local_use_off_path(socket);
    if read_local_use_off(socket).is_some_and(|note| note.pid == std::process::id() as i32) {
        let _ = std::fs::remove_file(path);
    }
}

fn read_local_use_off(socket: &Path) -> Option<LocalUseOff> {
    let data = std::fs::read(local_use_off_path(socket)).ok()?;
    serde_json::from_slice(&data).ok()
}

/// The hub of the running host that keeps this socket closed. `None` without a note, for the
/// note of a process that is gone, and while the state file beside it is another running
/// process's: a Tether started here since, such as the app, answers for itself. The host that
/// wrote the note records "off" in that file too.
pub fn local_use_off(socket: &Path) -> Option<String> {
    let note = read_local_use_off(socket)?;
    let writer = ServerState {
        pid: note.pid,
        process_started: note.process_started,
        server: ServerSwitch::Off,
        starting: false,
    };
    let another =
        read_state(socket).is_some_and(|state| state.pid != note.pid && state.process_is_alive());
    (writer.process_is_alive() && !another).then(|| origin_only(&note.hub))
}

/// Replaces `path` atomically with a file readable only by this user.
fn replace(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(contents)?;
    }
    std::fs::rename(&temporary, path)
}

/// Replaces the file atomically, readable only by this user.
pub fn write_state(socket: &Path, state: &ServerState) -> std::io::Result<()> {
    let json = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    replace(&state_path(socket), &json)
}

pub fn read_state(socket: &Path) -> Option<ServerState> {
    let data = std::fs::read(state_path(socket)).ok()?;
    serde_json::from_slice(&data).ok()
}

/// When `pid` started, in whole seconds since 1970, from the kernel's process table.
pub fn process_start_time(pid: i32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if written == size {
            Some(info.pbi_start_tvsec)
        } else {
            None
        }
    }
    #[cfg(target_os = "linux")]
    {
        let process = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let system = std::fs::read_to_string("/proc/stat").ok()?;
        let boot = system
            .lines()
            .find_map(|line| line.strip_prefix("btime "))?;
        // SAFETY: sysconf reads a system constant and takes no pointers.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        linux_start_time(&process, boot.parse().ok()?, hz.try_into().ok()?)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

#[cfg(target_os = "linux")]
fn linux_start_time(stat: &[u8], boot: u64, hz: u64) -> Option<u64> {
    // Field 2 (comm) can contain whitespace, ')' and non-UTF-8 bytes. Fields after its
    // closing ')' start at 3. Field 22 is the process start in clock ticks since boot.
    let end = stat.iter().rposition(|&b| b == b')')?;
    let rest = std::str::from_utf8(&stat[end + 1..]).ok()?;
    let ticks = rest.split_ascii_whitespace().nth(19)?.parse::<u64>().ok()?;
    boot.checked_add(ticks.checked_div(hz)?)
}

/// What the helper should make of a socket it cannot connect to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostState {
    /// No live process owns the socket: launch the app and wait.
    NotRunning,
    /// The app is running with its server switched off: tell the agent.
    ServerOff,
    /// The app is running and its server is on, or about to be: keep waiting.
    Starting,
    /// The host says that it is still getting ready to open its socket, for example listing the
    /// devices: keep waiting, for longer.
    Preparing,
}

pub fn host_state(socket: &Path) -> HostState {
    match read_state(socket) {
        Some(state) if state.process_is_alive() => match state.server {
            ServerSwitch::On if state.starting => HostState::Preparing,
            ServerSwitch::On => HostState::Starting,
            ServerSwitch::Off => HostState::ServerOff,
        },
        _ => HostState::NotRunning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("tether-state-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join("mcp.sock")
    }

    #[test]
    fn path_sits_next_to_the_socket() {
        assert_eq!(
            state_path(Path::new("/a/b/mcp.sock")),
            PathBuf::from("/a/b/mcp.sock.state")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_start_ticks_after_the_entire_process_name() {
        let stat = b"42 (a ) test\xff) R 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 350 23";
        assert_eq!(linux_start_time(stat, 1000, 100), Some(1003));
        assert_eq!(linux_start_time(b"42 (short) R 4", 1000, 100), None);
        assert_eq!(linux_start_time(stat, 1000, 0), None);
    }

    #[test]
    fn round_trips_and_reads_host_state() {
        let socket = scratch();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
        assert_eq!(host_state(&socket), HostState::ServerOff);
        write_state(&socket, &ServerState::current(ServerSwitch::On)).unwrap();
        assert_eq!(host_state(&socket), HostState::Starting);
        let state = read_state(&socket).unwrap();
        assert_eq!(state.pid, std::process::id() as i32);
        assert!(state.process_started.is_some());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(state_path(&socket))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_host_that_is_getting_ready_reads_as_on_to_older_readers() {
        let socket = scratch();
        write_state(&socket, &ServerState::starting()).unwrap();
        assert_eq!(host_state(&socket), HostState::Preparing);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(state_path(&socket)).unwrap()).unwrap();
        assert_eq!(written["server"], "on");
        assert_eq!(written["starting"], true);

        // A file from an older host has no such field, and a listening host writes none.
        write_state(&socket, &ServerState::current(ServerSwitch::On)).unwrap();
        let written = std::fs::read_to_string(state_path(&socket)).unwrap();
        assert!(!written.contains("starting"), "{written}");
        assert_eq!(host_state(&socket), HostState::Starting);

        // Left over from a process that is gone, or whose pid another process has now.
        let mut left = ServerState::starting();
        left.process_started = left.process_started.map(|t| t + 1);
        write_state(&socket, &left).unwrap();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        left.pid = i32::MAX - 7;
        write_state(&socket, &left).unwrap();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_host_that_takes_no_local_commands_is_named_while_it_runs() {
        use std::os::unix::fs::PermissionsExt;
        let socket = scratch();
        assert_eq!(local_use_off(&socket), None);
        write_local_use_off(
            &socket,
            "https://someone:secret@hub.example.com:8443/?token=x#y",
        )
        .unwrap();
        assert_eq!(
            local_use_off(&socket).as_deref(),
            Some("https://hub.example.com:8443")
        );
        let path = local_use_off_path(&socket);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(
            !written.contains("secret") && !written.contains("token"),
            "{written}"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // The host that wrote the note records "off" in the state file too.
        write_state(&socket, &ServerState::current(ServerSwitch::Off)).unwrap();
        assert!(local_use_off(&socket).is_some());
        // Another running process's state file is a Tether that answers for itself.
        let other = ServerState {
            pid: std::os::unix::process::parent_id() as i32,
            process_started: None,
            server: ServerSwitch::Off,
            starting: false,
        };
        write_state(&socket, &other).unwrap();
        assert_eq!(local_use_off(&socket), None);
        std::fs::remove_file(state_path(&socket)).unwrap();
        clear_local_use_off(&socket);
        assert!(!path.exists());

        // The note of a process that is gone says nothing, and another process does not remove it.
        let gone = LocalUseOff {
            pid: i32::MAX - 7,
            process_started: None,
            hub: "https://hub.example.com".into(),
        };
        std::fs::write(&path, serde_json::to_vec(&gone).unwrap()).unwrap();
        assert_eq!(local_use_off(&socket), None);
        clear_local_use_off(&socket);
        assert!(path.exists());
        std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_dead_or_reused_pid_is_not_running() {
        let socket = scratch();
        // A pid that cannot exist.
        let dead = ServerState {
            pid: i32::MAX - 7,
            process_started: None,
            server: ServerSwitch::Off,
            starting: false,
        };
        write_state(&socket, &dead).unwrap();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        // This pid, but a different start time: the pid was reused.
        let mut reused = ServerState::current(ServerSwitch::Off);
        reused.process_started = reused.process_started.map(|t| t + 1);
        write_state(&socket, &reused).unwrap();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        // Garbage reads as no file.
        std::fs::write(state_path(&socket), b"{").unwrap();
        assert_eq!(host_state(&socket), HostState::NotRunning);
        std::fs::remove_dir_all(socket.parent().unwrap()).unwrap();
    }
}
