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
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    let result = (|| {
        let mut pipe = child.stdout.take()?;
        let flags = fcntl_getfl(&pipe).ok()?;
        fcntl_setfl(&pipe, flags | OFlags::NONBLOCK).ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        while start.elapsed() < timeout {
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
