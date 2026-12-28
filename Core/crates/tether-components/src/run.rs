//! Running one command: bounded in time and output, with the whole process group ended when it
//! is stopped. The commands of `tools.rs` run here, and those `tether update` gives a package
//! manager.

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::fs::{OFlags, fcntl_setfl};
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::Cancel;

const QUERY_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
/// How long a stopped tool may take to clean up before it is killed.
const GRACE: Duration = Duration::from_secs(5);
/// Output kept of an installation: enough for a license text and what follows it.
const TAIL: usize = 256 << 10;
/// Licenses one installation may ask about.
const ANSWERS: usize = 16;

/// How long an operation goes on after somebody stopped it: `grace`, counted from the first look
/// that saw the stop, over everything the operation still does.
pub struct Patience<'a> {
    cancel: &'a Cancel,
    grace: Duration,
    since: Cell<Option<Instant>>,
}

impl<'a> Patience<'a> {
    pub fn new(cancel: &'a Cancel, grace: Duration) -> Self {
        Self {
            cancel,
            grace,
            since: Cell::new(None),
        }
    }

    pub fn is_over(&self) -> bool {
        if !self.cancel.is_set() {
            return false;
        }
        let since = self.since.get().unwrap_or_else(Instant::now);
        self.since.set(Some(since));
        since.elapsed() >= self.grace
    }
}

/// The output of a short query, or `None` when it failed, took too long, said too much or was
/// stopped.
pub fn query(command: Option<Command>, limit: usize, patience: &Patience<'_>) -> Option<Vec<u8>> {
    query_with_timeout(command?, limit, patience, QUERY_TIMEOUT)
}

/// Like `query`, with a caller-supplied time limit for longer transfers.
pub fn query_with_timeout(
    command: Command,
    limit: usize,
    patience: &Patience<'_>,
    timeout: Duration,
) -> Option<Vec<u8>> {
    run_query(command, limit, patience, timeout, false)
}

/// The version of the executable just staged by the Linux updater. It sees neither
/// the service's environment nor any argument from the hub.
pub fn new_program_version(program: &Path, folder: &Path) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command.arg("--version").env_clear().current_dir(folder);
    let cancel = Cancel::default();
    run_query(
        command,
        1024,
        &Patience::new(&cancel, Duration::ZERO),
        QUERY_TIMEOUT,
        true,
    )
}

/// A fork concurrent with the write can retain a writable descriptor until exec.
/// Linux refuses to start the new program in the meantime. Retry only that refusal,
/// never a program that started or a different error.
fn start_after_write(
    command: &mut Command,
    mut pause: impl FnMut(Duration) -> bool,
) -> Option<Child> {
    let mut delays = [5, 10, 20, 40, 80].into_iter();
    loop {
        match command.spawn() {
            Ok(child) => return Some(child),
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) => {
                if !pause(Duration::from_millis(delays.next()?)) {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

fn run_query(
    mut command: Command,
    limit: usize,
    patience: &Patience<'_>,
    timeout: Duration,
    just_written: bool,
) -> Option<Vec<u8>> {
    if patience.is_over() {
        return None;
    }
    let deadline = Instant::now().checked_add(timeout)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = if just_written && cfg!(target_os = "linux") {
        start_after_write(&mut command, |delay| {
            if Instant::now() + delay >= deadline || patience.is_over() {
                return false;
            }
            std::thread::sleep(delay);
            Instant::now() < deadline && !patience.is_over()
        })?
    } else {
        command.spawn().ok()?
    };
    drop(command);
    let mut pipe = child.stdout.take()?;
    let mut bytes = Vec::new();
    let mut buffer = [0; 16 << 10];
    let ok = fcntl_setfl(&pipe, OFlags::NONBLOCK).is_ok()
        && loop {
            match pipe.read(&mut buffer) {
                Ok(0) => break true,
                Ok(count) if bytes.len() + count <= limit => {
                    bytes.extend_from_slice(&buffer[..count]);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if Instant::now() > deadline || patience.is_over() {
                        break false;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => (),
                _ => break false,
            }
        };
    if !ok {
        end(&mut child, Duration::ZERO);
        return None;
    }
    // The output has ended, so the program is about to.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline && !patience.is_over() => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => {
                end(&mut child, Duration::ZERO);
                return None;
            }
        }
    };
    status.success().then_some(bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// The tool ended by itself; whether it reported success.
    Exited(bool),
    TimedOut,
    Cancelled,
    /// Tether stopped waiting for it; the tool goes on by itself.
    Left,
    /// Stopped because the disk was about to fill up.
    DiskLow,
    NotStarted,
}

pub struct Limits<'a> {
    pub deadline: Instant,
    pub patience: &'a Patience<'a>,
    /// What to do with a tool that still runs when the patience is over: leave it alone, because
    /// half its work is worse than all of it, or end it.
    pub leave: bool,
    /// Asked about once a second; true stops the tool.
    pub disk_low: &'a dyn Fn() -> bool,
}

/// Runs an installer or a removal to its end. `accept` answers yes to its questions, a bounded
/// number of times; otherwise it reads an end of input. `output` gets each piece of text.
pub fn work(
    command: Option<Command>,
    lock: BorrowedFd<'_>,
    accept: bool,
    limits: &Limits<'_>,
    mut output: impl FnMut(&str),
) -> (Ended, Vec<u8>) {
    let Some(mut command) = command else {
        return (Ended::NotStarted, Vec::new());
    };
    let Ok((reader, writer)) = std::io::pipe() else {
        return (Ended::NotStarted, Vec::new());
    };
    let Ok(errors) = writer.try_clone() else {
        return (Ended::NotStarted, Vec::new());
    };
    command
        .stdin(if accept {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(writer)
        .stderr(errors)
        .process_group(0);
    let lock = lock.as_raw_fd();
    let leave = limits.leave;
    // SAFETY: fcntl and signal are async-signal-safe, and the caller keeps the lock open during
    // the spawn.
    unsafe {
        command.pre_exec(move || {
            fcntl_setfd(BorrowedFd::borrow_raw(lock), FdFlags::empty())?;
            if leave {
                // Nobody reads its output once it is left alone, and that must not end it.
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            Ok(())
        });
    }
    let spawned = command.spawn();
    // The command holds this process's copies of the pipe's writing end.
    drop(command);
    let Ok(mut child) = spawned else {
        return (Ended::NotStarted, Vec::new());
    };
    if let Some(mut stdin) = child.stdin.take() {
        // Fits the pipe's buffer, so it cannot block. A tool that asked nothing may be gone.
        let _ = stdin.write_all("y\n".repeat(ANSWERS).as_bytes());
    }
    let mut reader = std::fs::File::from(OwnedFd::from(reader));
    let mut tail = VecDeque::with_capacity(TAIL);
    let mut buffer = vec![0; 16 << 10];
    let _ = fcntl_setfl(&reader, OFlags::NONBLOCK);
    let mut read_all = |tail: &mut VecDeque<u8>| {
        // Bounded per call, so a tool that never stops talking cannot hide the clock.
        for _ in 0..64 {
            match reader.read(&mut buffer) {
                Ok(count) if count > 0 => {
                    let extra = (tail.len() + count).saturating_sub(TAIL);
                    tail.drain(..extra.min(tail.len()));
                    tail.extend(&buffer[..count]);
                    output(&String::from_utf8_lossy(&buffer[..count]));
                }
                _ => return,
            }
        }
    };
    let mut disk_checked = Instant::now();
    let ended = loop {
        read_all(&mut tail);
        match child.try_wait() {
            Ok(Some(status)) => {
                read_all(&mut tail);
                break Ended::Exited(status.success());
            }
            Ok(None) => (),
            Err(_) => break Ended::Exited(false),
        }
        let stop = if limits.patience.is_over() {
            Some(if leave { Ended::Left } else { Ended::Cancelled })
        } else if Instant::now() >= limits.deadline {
            Some(Ended::TimedOut)
        } else if disk_checked.elapsed() >= Duration::from_secs(1) {
            disk_checked = Instant::now();
            (limits.disk_low)().then_some(Ended::DiskLow)
        } else {
            None
        };
        if stop == Some(Ended::Left) {
            // Only collects the exit status, should this process live that long.
            let _ = std::thread::Builder::new()
                .name("components-tool".into())
                .spawn(move || child.wait());
            break Ended::Left;
        }
        if let Some(stop) = stop {
            end(&mut child, GRACE);
            read_all(&mut tail);
            break stop;
        }
        std::thread::sleep(POLL);
    };
    (ended, tail.into())
}

/// Asks the tool and everything it started to end, then makes them.
fn end(child: &mut Child, grace: Duration) {
    let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    if let Some(group) = group {
        let _ = kill_process_group(group, Signal::TERM);
    }
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(POLL);
    }
    // The leader's number stays taken while any process of its group lives.
    if let Some(group) = group {
        let _ = kill_process_group(group, Signal::KILL);
    }
    let _ = child.wait();
}

/// The last percentage in a piece of tool output: `[====  ] 35% Unzipping`, `12.5% (1 GB of 8)`.
pub(crate) fn percent(text: &str) -> Option<u8> {
    let before = &text[..text.rfind('%')?];
    let start = before
        .rfind(|c: char| !c.is_ascii_digit() && c != '.')
        .map_or(0, |at| {
            at + before[at..].chars().next().map_or(1, char::len_utf8)
        });
    let number: f64 = before[start..].parse().ok()?;
    (0.0..=100.0).contains(&number).then_some(number as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_new_program_can_start_when_its_last_writer_closes() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("program");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"#!/bin/sh\necho version\n").unwrap();
        file.set_permissions(std::fs::Permissions::from_mode(0o700))
            .unwrap();
        let mut command = Command::new(&path);
        command.stdout(Stdio::piped());

        // A writer that stays open cannot keep the updater here indefinitely.
        let mut waits = 0;
        assert!(
            start_after_write(&mut command, |_| {
                waits += 1;
                true
            })
            .is_none()
        );
        assert_eq!(waits, 5);

        let mut writer = Some(file);
        let child = start_after_write(&mut command, |_| {
            drop(writer.take());
            true
        })
        .unwrap();
        assert!(writer.is_none());
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"version\n");

        let mut absent = Command::new(folder.path().join("absent"));
        assert!(start_after_write(&mut absent, |_| panic!("retried another error")).is_none());
    }

    #[test]
    fn percentages_are_read_from_both_tools() {
        assert_eq!(percent("[=====      ] 35% Unzipping..."), Some(35));
        assert_eq!(
            percent("Downloading iOS 26.0: 12.9% (1 GB of 8 GB)"),
            Some(12)
        );
        assert_eq!(percent("1% 2% 99%\r"), Some(99));
        assert_eq!(percent("…7%"), Some(7));
        for text in ["", "%", "no", "x%", "400%", "1.2.3%"] {
            assert_eq!(percent(text), None, "{text}");
        }
    }
}
