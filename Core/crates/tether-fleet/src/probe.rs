use std::ffi::OsStr;
use std::io::{ErrorKind, Read};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    for key in ["HOME", "USER", "LOGNAME", "TMPDIR", "TERM", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

pub fn read(command: &mut Command, timeout: Duration, limit: usize) -> Option<(bool, String)> {
    read_while(command, timeout, limit, &mut |_| true)
}

/// Keep servicing the caller while waiting for this one bounded child.
/// A lost hold stops the child just like a deadline or an oversized response.
pub fn read_while(
    command: &mut Command,
    timeout: Duration,
    limit: usize,
    active: &mut dyn FnMut(Duration) -> bool,
) -> Option<(bool, String)> {
    let start = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        let mut pipe = child.stdout.take()?;
        let flags = fcntl_getfl(&pipe).ok()?;
        fcntl_setfl(&pipe, flags | OFlags::NONBLOCK).ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        while let Some(remaining) = timeout.checked_sub(start.elapsed()) {
            if remaining.is_zero() || !active(remaining) || start.elapsed() >= timeout {
                return None;
            }
            match pipe.read(&mut buffer) {
                Ok(0) => {
                    if let Some(status) = child.try_wait().ok()? {
                        return Some((status.success(), String::from_utf8(bytes).ok()?));
                    }
                }
                Ok(count) if bytes.len() + count <= limit => {
                    bytes.extend_from_slice(&buffer[..count]);
                    continue;
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => (),
                _ => return None,
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_hold_stops_one_pending_probe_without_returning_partial_output() {
        let root = tempfile::tempdir().unwrap();
        let mut cmd = command("/bin/sh");
        cmd.current_dir(root.path()).args([
            "-c",
            "echo started >> attempts; printf partial; exec /bin/sleep 30",
        ]);
        let start = Instant::now();
        let mut cancelled = false;
        let read = read_while(&mut cmd, Duration::from_secs(10), 100, &mut |remaining| {
            assert!(remaining <= Duration::from_secs(10));
            cancelled = std::fs::read_to_string(root.path().join("attempts"))
                .is_ok_and(|attempts| attempts == "started\n");
            !cancelled
        });
        assert!(cancelled);
        assert!(read.is_none());
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(
            std::fs::read_to_string(root.path().join("attempts")).unwrap(),
            "started\n"
        );
    }

    #[test]
    fn a_late_progress_check_cannot_rescue_a_timed_out_probe() {
        let mut cmd = command("/bin/echo");
        cmd.arg("late");
        let read = read_while(
            &mut cmd,
            Duration::from_millis(100),
            100,
            &mut |remaining| {
                std::thread::sleep(remaining + Duration::from_millis(5));
                true
            },
        );
        assert!(read.is_none());
    }

    #[test]
    fn probes_bound_time_and_output_and_distinguish_nonzero_status() {
        let timeout = Duration::from_secs(2);
        let mut shell = command("/bin/sh");
        assert!(
            shell
                .get_envs()
                .all(|(key, _)| !key.to_string_lossy().starts_with("TETHER_"))
        );
        shell.args(["-c", "printf test; exit 1"]);
        assert_eq!(read(&mut shell, timeout, 4), Some((false, "test".into())));
        assert!(read(&mut shell, timeout, 3).is_none());
        assert!(
            read(
                command("/bin/sleep").arg("10"),
                Duration::from_millis(20),
                4
            )
            .is_none()
        );
    }
}
