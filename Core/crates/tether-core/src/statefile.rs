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
}

impl ServerState {
    /// This process, with the server on or off.
    pub fn current(server: ServerSwitch) -> Self {
        let pid = std::process::id() as i32;
        Self {
            pid,
            process_started: process_start_time(pid),
            server,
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

/// Replaces the file atomically, readable only by this user.
pub fn write_state(socket: &Path, state: &ServerState) -> std::io::Result<()> {
    let path = state_path(socket);
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let temporary = path.with_extension(format!("state.{}.tmp", std::process::id()));
    let json = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&json)?;
    }
    std::fs::rename(&temporary, &path)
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
}

pub fn host_state(socket: &Path) -> HostState {
    match read_state(socket) {
        Some(state) if state.process_is_alive() => match state.server {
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
    fn a_dead_or_reused_pid_is_not_running() {
        let socket = scratch();
        // A pid that cannot exist.
        let dead = ServerState {
            pid: i32::MAX - 7,
            process_started: None,
            server: ServerSwitch::Off,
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
