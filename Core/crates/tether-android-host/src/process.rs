//! Which process is which. A process id is reused once its process ends, so the host names a
//! process by its id, the time it started and its command line, and signals one only when all
//! three still match what it recorded.

use serde::{Deserialize, Serialize};

/// A process as the host recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: i32,
    /// When the process started, in microseconds since 1970 on macOS and in clock ticks since
    /// boot on Linux. Only compared with values read the same way on the same machine.
    pub started: u64,
    /// The arguments it was started with, the program first.
    pub command: Vec<String>,
}

impl ProcessIdentity {
    /// The process with this id as it is now, or `None` when there is none (or it belongs to
    /// another user, whose arguments cannot be read).
    pub fn of(pid: i32) -> Option<Self> {
        if pid <= 0 {
            return None;
        }
        let (started, command) = platform::read(pid)?;
        Some(Self {
            pid,
            started,
            command,
        })
    }

    /// Whether the process with this id is still the one recorded.
    pub fn is_alive(&self) -> bool {
        Self::of(self.pid).as_ref() == Some(self)
    }

    /// Sends `signal` only if the process with this id is still the one recorded. Says whether it
    /// was sent.
    pub fn signal(&self, signal: i32) -> bool {
        if !self.is_alive() {
            return false;
        }
        // SAFETY: `kill` takes plain integers and has no memory effects.
        unsafe { libc::kill(self.pid, signal) == 0 }
    }

    /// A time on the same scale as `started` for "now", to tell a process started after a moment
    /// the host wrote down from one that was already running.
    pub fn clock_now() -> Option<u64> {
        platform::now()
    }

    /// Every process this user can read the arguments of, as it is now.
    pub fn all() -> Vec<Self> {
        platform::pids().into_iter().filter_map(Self::of).collect()
    }

    /// What tells this boot of the machine from the last one. On Linux a start time counts from
    /// boot, so a marker from before a reboot could otherwise prove a new process.
    pub fn boot() -> Option<String> {
        platform::boot()
    }

    /// The variable `name` of the environment it was started with, or `None` when it has none or
    /// the environment cannot be read.
    pub fn variable(&self, name: &str) -> Option<String> {
        let entries = platform::environment(self.pid)?;
        let value = entries.split(|&byte| byte == 0).find_map(|entry| {
            let rest = entry.strip_prefix(name.as_bytes())?;
            rest.strip_prefix(b"=")
        })?;
        let value = String::from_utf8_lossy(value).into_owned();
        // Read by process id: it has to be the same process still.
        self.is_alive().then_some(value)
    }

    /// The TCP ports this process listens on, or `None` when they cannot be read.
    pub fn listening_ports(&self) -> Option<std::collections::BTreeSet<u16>> {
        if !self.is_alive() {
            return None;
        }
        platform::listening_ports(self.pid)
    }

    /// The value of `name` in the arguments (`-avd NAME`), if present.
    pub fn argument(&self, name: &str) -> Option<&str> {
        self.command
            .iter()
            .position(|argument| argument == name)
            .and_then(|index| self.command.get(index + 1))
            .map(String::as_str)
    }
}

/// The ports in `lsof -Fn` output: lines like `n127.0.0.1:5600`, `n*:8600` or `n[::1]:5601`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lsof_ports(text: &str) -> std::collections::BTreeSet<u16> {
    text.lines()
        .filter_map(|line| line.strip_prefix('n'))
        .filter_map(|name| name.rsplit_once(':'))
        .filter_map(|(_, port)| port.parse().ok())
        .collect()
}

/// The listening ports (state `0A`) among `inodes` in a `/proc/net/tcp` table.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn proc_net_listeners(
    text: &str,
    inodes: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<u16> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let local = fields.get(1)?;
            let state = fields.get(3)?;
            let inode = fields.get(9)?;
            if *state != "0A" || !inodes.contains(*inode) {
                return None;
            }
            u16::from_str_radix(local.rsplit_once(':')?.1, 16).ok()
        })
        .collect()
}

#[cfg(target_os = "macos")]
mod platform {
    use std::mem::{MaybeUninit, size_of};

    pub fn read(pid: i32) -> Option<(u64, Vec<String>)> {
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the buffer is exactly one `proc_bsdinfo`, which is what the flavour writes.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: `proc_pidinfo` filled the whole structure.
        let info = unsafe { info.assume_init() };
        let started = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
        Some((started, arguments(pid)?))
    }

    fn arguments(pid: i32) -> Option<Vec<String>> {
        split(&started_with(pid)?).map(|(arguments, _)| arguments)
    }

    /// The environment, each entry ended by a zero.
    pub fn environment(pid: i32) -> Option<Vec<u8>> {
        split(&started_with(pid)?).map(|(_, environment)| environment)
    }

    /// `KERN_PROCARGS2`: the argument count, the executable path, padding, the arguments, then
    /// the environment.
    fn started_with(pid: i32) -> Option<Vec<u8>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        // SAFETY: asking for the size only; no buffer is written.
        let status = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 || size < 4 {
            return None;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: the buffer holds `size` bytes, which `sysctl` will not exceed.
        let status = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 || size < 4 {
            return None;
        }
        buffer.truncate(size);
        Some(buffer)
    }

    /// The arguments and the environment in what [`started_with`] read.
    fn split(buffer: &[u8]) -> Option<(Vec<String>, Vec<u8>)> {
        let count = i32::from_ne_bytes(buffer[..4].try_into().ok()?).max(0) as usize;
        let mut rest = &buffer[4..];
        // Skip the executable path and the zeros after it.
        let end = rest.iter().position(|&byte| byte == 0)?;
        rest = &rest[end..];
        let start = rest
            .iter()
            .position(|&byte| byte != 0)
            .unwrap_or(rest.len());
        rest = &rest[start..];
        let mut arguments = Vec::with_capacity(count);
        for _ in 0..count {
            if rest.is_empty() {
                return None;
            }
            let end = rest.iter().position(|&byte| byte == 0);
            let end = end.unwrap_or(rest.len());
            arguments.push(String::from_utf8_lossy(&rest[..end]).into_owned());
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        Some((arguments, rest.to_vec()))
    }

    /// From `lsof`, which comes with macOS: the structures behind it have no stable layout in
    /// the `libc` crate.
    pub fn listening_ports(pid: i32) -> Option<std::collections::BTreeSet<u16>> {
        let output = std::process::Command::new("/usr/sbin/lsof")
            .args([
                "-a",
                "-p",
                &pid.to_string(),
                "-iTCP",
                "-sTCP:LISTEN",
                "-nP",
                "-Fn",
            ])
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        // `lsof` exits with 1 when the process has no such socket.
        Some(super::lsof_ports(&String::from_utf8_lossy(&output.stdout)))
    }

    pub fn pids() -> Vec<i32> {
        // SAFETY: a null buffer asks for the count only.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0i32; count as usize + 64];
        let bytes = (pids.len() * size_of::<i32>()) as i32;
        // SAFETY: the buffer holds `bytes` bytes of process ids.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(count.max(0) as usize);
        pids.retain(|&pid| pid > 0);
        pids
    }

    /// The kernel's identifier of this boot. Not `kern.boottime`: that moves whenever the clock
    /// is set, and every marker of a running worker would then stop proving its process.
    pub fn boot() -> Option<String> {
        let mut buffer = [0u8; 64];
        let mut size: libc::size_t = buffer.len();
        // SAFETY: the name is a C string and `sysctlbyname` writes at most `size` bytes.
        let status = unsafe {
            libc::sysctlbyname(
                c"kern.bootsessionuuid".as_ptr(),
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 {
            return None;
        }
        let text = std::ffi::CStr::from_bytes_until_nul(&buffer)
            .ok()?
            .to_str()
            .ok()?;
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn now() -> Option<u64> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(now.as_micros() as u64)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    pub fn read(pid: i32) -> Option<(u64, Vec<String>)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let started = start_ticks(&stat)?;
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let mut command: Vec<String> = raw
            .split(|&byte| byte == 0)
            .map(|piece| String::from_utf8_lossy(piece).into_owned())
            .collect();
        if command.last().is_some_and(String::is_empty) {
            command.pop();
        }
        if command.is_empty() {
            // A zombie or a kernel thread: nothing the host could have started.
            return None;
        }
        Some((started, command))
    }

    /// The environment, each entry ended by a zero.
    pub fn environment(pid: i32) -> Option<Vec<u8>> {
        std::fs::read(format!("/proc/{pid}/environ")).ok()
    }

    /// Field 22 of `/proc/<pid>/stat`, counted after the command name, which may hold spaces
    /// and parentheses of its own.
    pub(super) fn start_ticks(stat: &str) -> Option<u64> {
        let after = &stat[stat.rfind(')')? + 1..];
        after.split_whitespace().nth(19)?.parse().ok()
    }

    /// The process's socket inodes, looked up in the kernel's TCP tables.
    pub fn listening_ports(pid: i32) -> Option<std::collections::BTreeSet<u16>> {
        let mut inodes = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(format!("/proc/{pid}/fd")).ok()?.flatten() {
            if let Ok(target) = std::fs::read_link(entry.path())
                && let Some(inode) = target
                    .to_str()
                    .and_then(|text| text.strip_prefix("socket:["))
                    .and_then(|rest| rest.strip_suffix(']'))
            {
                inodes.insert(inode.to_owned());
            }
        }
        let mut ports = std::collections::BTreeSet::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let Ok(text) = std::fs::read_to_string(table) else {
                continue;
            };
            ports.extend(super::proc_net_listeners(&text, &inodes));
        }
        Some(ports)
    }

    pub fn pids() -> Vec<i32> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect()
    }

    pub fn boot() -> Option<String> {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        Some(id.trim().to_owned()).filter(|id| !id.is_empty())
    }

    pub fn now() -> Option<u64> {
        let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
        let seconds: f64 = uptime.split_whitespace().next()?.parse().ok()?;
        // SAFETY: `sysconf` reads a constant.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        // `/proc/uptime` is rounded to hundredths of a second, and a start time is counted in
        // whole ticks: two ticks back keeps a process started just after this moment from
        // looking older than it.
        (ticks > 0).then(|| ((seconds * ticks as f64) as u64).saturating_sub(2))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    pub fn read(_pid: i32) -> Option<(u64, Vec<String>)> {
        None
    }

    pub fn environment(_pid: i32) -> Option<Vec<u8>> {
        None
    }

    pub fn pids() -> Vec<i32> {
        Vec::new()
    }

    pub fn listening_ports(_pid: i32) -> Option<std::collections::BTreeSet<u16>> {
        None
    }

    pub fn boot() -> Option<String> {
        None
    }

    pub fn now() -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_its_own_process() {
        let me = ProcessIdentity::of(std::process::id() as i32).expect("own process");
        assert!(!me.command.is_empty());
        assert!(me.is_alive());
        assert!(me.started <= ProcessIdentity::clock_now().unwrap());
    }

    #[test]
    fn a_changed_start_time_or_command_is_another_process() {
        let me = ProcessIdentity::of(std::process::id() as i32).unwrap();
        let mut earlier = me.clone();
        earlier.started -= 1;
        assert!(!earlier.is_alive());
        // Signal 0 checks without sending; a mismatch must not even get that far.
        assert!(!earlier.signal(0));
        let mut renamed = me.clone();
        renamed.command.push("-avd".into());
        assert!(!renamed.signal(0));
        assert!(me.signal(0));
    }

    #[test]
    fn lists_its_own_process_and_knows_the_boot() {
        let me = std::process::id() as i32;
        assert!(
            ProcessIdentity::all()
                .iter()
                .any(|process| process.pid == me)
        );
        // An identifier, not a time: the clock can be set while a worker runs.
        let boot = ProcessIdentity::boot().unwrap();
        assert!(uuid::Uuid::parse_str(&boot).is_ok(), "{boot}");
    }

    #[test]
    fn sees_its_own_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = ProcessIdentity::of(std::process::id() as i32).unwrap();
        assert!(me.listening_ports().unwrap().contains(&port));
    }

    #[test]
    fn reads_listening_ports_from_lsof_and_proc() {
        let lsof = "p42\nf7\nn127.0.0.1:5600\nf8\nn*:8600\nf9\nn[::1]:5601\n";
        assert_eq!(
            lsof_ports(lsof).into_iter().collect::<Vec<_>>(),
            vec![5600, 5601, 8600]
        );
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:15E0 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1\n   1: 0100007F:15E1 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 112 1\n   2: 00000000:2198 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 999 1\n";
        let inodes = ["111".to_owned(), "112".to_owned()].into_iter().collect();
        assert_eq!(
            proc_net_listeners(table, &inodes)
                .into_iter()
                .collect::<Vec<_>>(),
            vec![5600]
        );
    }

    #[test]
    fn reads_the_environment_a_process_was_started_with() {
        let mut child = std::process::Command::new("/bin/bash")
            .args(["-c", "read line"])
            .env("TETHER_TEST_HOME", "/Users/someone/a b")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Until it runs its program, a child still has the environment of this process.
        let process = loop {
            match ProcessIdentity::of(child.id() as i32) {
                Some(process) if process.command.first().is_some_and(|it| it == "/bin/bash") => {
                    break process;
                }
                _ => std::thread::yield_now(),
            }
        };
        let home = process.variable("TETHER_TEST_HOME");
        let part = process.variable("TETHER_TEST");
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(part, None, "a part of a name is not the name");
        // macOS hides the environment of its own programs.
        if cfg!(target_os = "linux") {
            assert_eq!(home.as_deref(), Some("/Users/someone/a b"));
        }
        assert_eq!(process.variable("TETHER_TEST_HOME"), None, "it has ended");
    }

    #[test]
    fn finds_an_argument_value() {
        let identity = ProcessIdentity {
            pid: 1,
            started: 0,
            command: vec!["emulator".into(), "-avd".into(), "TetherTest-A".into()],
        };
        assert_eq!(identity.argument("-avd"), Some("TetherTest-A"));
        assert_eq!(identity.argument("-port"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_the_start_time_after_a_name_with_spaces() {
        let stat = "42 (a (b) c) S 1 42 42 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 0 0";
        assert_eq!(platform::start_ticks(stat), Some(987654));
    }
}
