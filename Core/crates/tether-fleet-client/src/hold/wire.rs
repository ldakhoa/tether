//! The private socket between a `tether-fleet device` command and its holder: one request and one
//! answer per connection, each a big-endian `u32` length followed by that many bytes of JSON.

use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::problem::Problem;

/// A flow may be 1 MiB of YAML, which JSON can escape to more.
pub(super) const MAX_CALL: usize = 4 * 1024 * 1024;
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
}
