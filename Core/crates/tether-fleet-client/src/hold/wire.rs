//! The private socket between a `tether-fleet device` command and its holder: one request and one
//! answer per connection, each a big-endian `u32` length followed by that many bytes of JSON.
//!
//! Before the answer to `device shell` comes what its command prints, in frames of their own: the
//! first byte says which stream, the next three how many bytes follow. An answer to it is short,
//! so its first byte is always zero.

use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tether_hub_link::lease::MAX_CHUNK;

use crate::lease_channel::commands::Event;
use crate::problem::Problem;

/// What a command in the emulator reads may be 8 MiB, base64 makes it larger. A flow may be 1 MiB
/// of YAML, which JSON can escape to more.
pub(super) const MAX_CALL: usize = 12 * 1024 * 1024;
/// A screenshot is at most 8 MiB, base64 makes it larger.
pub(super) const MAX_ANSWER: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Call {
    /// The `tether-fleet` version that sent it. A holder answers only its own version.
    pub version: String,
    /// A Fleet MCP device tool name, or `disconnect`.
    pub tool: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Answer {
    /// `done`, `failed`, `declined`, `refused` (nothing was sent to the device) or `unknown`.
    pub outcome: String,
    pub code: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
    /// What went wrong, as [`Problem::json`] writes it; absent when nothing did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Value>,
}

impl Answer {
    pub fn done(text: impl Into<String>) -> Self {
        Self {
            outcome: "done".into(),
            code: crate::session::exit::OK,
            text: Some(text.into()),
            image: None,
            problem: None,
        }
    }

    /// `outcome` is `failed`, `declined`, `refused` or `unknown`.
    pub fn failed(outcome: &str, problem: &Problem) -> Self {
        Self {
            outcome: outcome.into(),
            code: problem.exit_status(),
            text: Some(problem.message().to_owned()),
            image: None,
            problem: Some(problem.json()),
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub(super) struct Image {
    pub mime: String,
    pub data: String,
}

pub(super) fn write_frame(
    stream: &mut impl Write,
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(&data)?;
    stream.flush()
}

pub(super) fn read_frame<T: for<'a> Deserialize<'a>>(
    stream: &mut impl Read,
    limit: usize,
) -> io::Result<T> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

const STDOUT: u8 = 1;
const STDERR: u8 = 2;

/// Passes on one piece of what a command printed.
pub(super) async fn print(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    event: &Event,
) -> io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let (kind, bytes) = match event {
        Event::Stdout(bytes) => (STDOUT, bytes),
        Event::Stderr(bytes) => (STDERR, bytes),
        Event::Exited(_) => return Ok(()),
    };
    if bytes.len() > MAX_CHUNK {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let header = (u32::from(kind) << 24) | bytes.len() as u32;
    stream.write_all(&header.to_be_bytes()).await?;
    stream.write_all(bytes).await?;
    stream.flush().await
}

/// How a `device shell` call ended.
pub(super) enum Shell {
    Answered(Answer),
    /// The holder went away without an answer.
    Lost,
    /// This computer could not take the output. Leaving the connection ends the command.
    Unwritable,
}

/// Sends one `device shell` call and writes what its command prints as it comes.
pub(super) fn exchange_printing(
    stream: &mut UnixStream,
    call: &Call,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Shell {
    if write_frame(stream, call, MAX_CALL).is_err() {
        return Shell::Lost;
    }
    loop {
        let mut header = [0; 4];
        if stream.read_exact(&mut header).is_err() {
            return Shell::Lost;
        }
        let [kind, ..] = header;
        if kind == 0 {
            let answer = read_frame(&mut header.as_slice().chain(&mut *stream), MAX_ANSWER);
            return answer.map_or(Shell::Lost, Shell::Answered);
        }
        let size = (u32::from_be_bytes(header) & 0x00FF_FFFF) as usize;
        if size > MAX_CHUNK || !matches!(kind, STDOUT | STDERR) {
            return Shell::Lost;
        }
        let mut bytes = vec![0; size];
        if stream.read_exact(&mut bytes).is_err() {
            return Shell::Lost;
        }
        let written = if kind == STDOUT {
            stdout.write_all(&bytes).and_then(|()| stdout.flush())
        } else {
            stderr.write_all(&bytes).and_then(|()| stderr.flush())
        };
        if written.is_err() {
            return Shell::Unwritable;
        }
    }
}

/// The user ID of the process at the other end of a Unix socket.
pub(super) fn peer_uid(stream: &impl AsFd) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let fd = stream.as_fd().as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut credentials = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `credentials` is a writable ucred and `size` holds its length.
        let status = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut size,
            )
        };
        if status != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(credentials.uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let mut uid = 0;
        let mut gid = 0;
        // SAFETY: both pointers are valid for writes.
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
}

/// Sends one call and waits for its answer. `None` means the holder went away after the call may
/// have been delivered, so its outcome is unknown.
pub(super) fn exchange(stream: &mut UnixStream, call: &Call) -> Option<Answer> {
    write_frame(stream, call, MAX_CALL).ok()?;
    read_frame(stream, MAX_ANSWER).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_bounded_and_peers_are_this_user() {
        let (mut left, mut right) = UnixStream::pair().unwrap();
        assert_eq!(
            peer_uid(&left).unwrap(),
            rustix::process::geteuid().as_raw()
        );
        let call = Call {
            version: "1".into(),
            tool: "tap".into(),
            arguments: Map::new(),
        };
        write_frame(&mut left, &call, MAX_CALL).unwrap();
        let back: Call = read_frame(&mut right, MAX_CALL).unwrap();
        assert_eq!(back.tool, "tap");
        right.write_all(&u32::MAX.to_be_bytes()).unwrap();
        assert!(read_frame::<Call>(&mut left, MAX_CALL).is_err());
        assert!(write_frame(&mut left, &"x".repeat(32), 8).is_err());
    }

    /// Writes `events` and then an answer as a holder does, and reads them as `device shell` does.
    async fn shell(events: Vec<Event>, stdout: &mut (impl Write + Send)) -> (Shell, Vec<u8>) {
        let (left, mut right) = UnixStream::pair().unwrap();
        left.set_nonblocking(true).unwrap();
        let mut left = tokio::net::UnixStream::from_std(left).unwrap();
        let holder = async move {
            let _: Call = tether_hub_link::agent::receive(&mut left, MAX_CALL)
                .await
                .unwrap();
            for event in events {
                if print(&mut left, &event).await.is_err() {
                    return;
                }
            }
            let _ =
                tether_hub_link::agent::send(&mut left, &Answer::done("Ran."), MAX_ANSWER).await;
        };
        let holder = tokio::spawn(holder);
        let mut stderr = Vec::new();
        let call = Call {
            version: "1".into(),
            tool: "run_in_guest".into(),
            arguments: Map::new(),
        };
        let shell = tokio::task::block_in_place(|| {
            exchange_printing(&mut right, &call, stdout, &mut stderr)
        });
        drop(right);
        holder.await.unwrap();
        (shell, stderr)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_command_prints_arrives_byte_for_byte_before_the_answer() {
        let every: Vec<u8> = (0..=255).cycle().take(MAX_CHUNK).collect();
        let events = vec![
            Event::Stdout(every.clone()),
            Event::Stderr(b"warning".to_vec()),
            Event::Stdout(Vec::new()),
            Event::Stdout(b"\0{}".to_vec()),
        ];
        let mut stdout = Vec::new();
        let (shell, stderr) = shell(events, &mut stdout).await;
        let Shell::Answered(answer) = shell else {
            panic!("no answer");
        };
        assert_eq!(answer.text.as_deref(), Some("Ran."));
        assert_eq!(stdout, [every.as_slice(), b"\0{}"].concat());
        assert_eq!(stderr, b"warning");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_piece_that_is_too_large_or_cannot_be_written_ends_the_call() {
        let large = vec![Event::Stdout(vec![0; MAX_CHUNK + 1])];
        let (lost, _) = shell(large, &mut Vec::new()).await;
        assert!(matches!(lost, Shell::Lost));

        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (full, _) = shell(vec![Event::Stdout(b"x".to_vec())], &mut Full).await;
        assert!(matches!(full, Shell::Unwritable));
    }
}
