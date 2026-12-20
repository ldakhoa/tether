//! The listening Unix socket: created private (0600), replacing a stale one, never stealing a
//! live one.

use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use socket2::{Domain, SockAddr, Socket, Type};

/// `sockaddr_un.sun_path` holds 104 bytes on Darwin, including the terminating NUL.
pub const MAX_SOCKET_PATH: usize = 103;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SocketError {
    #[error(
        "The socket path {path} is {length} bytes long; Unix sockets allow at most {MAX_SOCKET_PATH}."
    )]
    PathTooLong { path: String, length: usize },
    #[error("Another Tether is already serving agents at {0}.")]
    AlreadyRunning(String),
    #[error("{0} exists and is not a socket, so Tether left it alone.")]
    NotASocket(String),
    #[error("{0}")]
    System(String),
}

fn system(what: &str, path: &Path, error: std::io::Error) -> SocketError {
    SocketError::System(format!("Could not {what} {}: {error}.", path.display()))
}

pub fn check_length(path: &Path) -> Result<(), SocketError> {
    let length = path.as_os_str().len();
    if length > MAX_SOCKET_PATH || length == 0 {
        return Err(SocketError::PathTooLong {
            path: path.display().to_string(),
            length,
        });
    }
    Ok(())
}

/// Removes a socket nobody listens on; refuses a live one or a file that is not a socket.
fn clear_stale(path: &Path) -> Result<(), SocketError> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(system("inspect", path, error)),
    };
    if !metadata.file_type().is_socket() {
        return Err(SocketError::NotASocket(path.display().to_string()));
    }
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => Err(SocketError::AlreadyRunning(path.display().to_string())),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::NotFound
            ) =>
        {
            match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(system("remove the stale socket", path, error)),
            }
        }
        Err(error) => Err(system("probe", path, error)),
    }
}

fn prepare(path: &Path) -> Result<(), SocketError> {
    check_length(path)?;
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| system("create the folder", parent, e))?;
    }
    Ok(())
}

/// A lock held while updating the initial state or serving the socket.
pub(super) struct SocketLock(std::fs::File);

impl Drop for SocketLock {
    fn drop(&mut self) {
        // A concurrent spawn may have inherited the descriptor until exec. Closing
        // our copy alone would leave the lock held across the next start.
        // SAFETY: the file still owns the locked descriptor until this drop returns.
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

/// Serialize ownership of a socket and its state across processes. Keep the same lock file
/// across restarts: the socket is unlinked on stop and the state is replaced on each write.
/// In particular, a second launch cannot mistake a bound but not yet listening socket for a
/// stale one or publish "off" while the first server is still draining calls.
pub(super) fn claim(path: &Path) -> Result<SocketLock, SocketError> {
    prepare(path)?;
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(name)
        .map_err(|e| system("open the lock for", path, e))?;
    // SAFETY: file owns this descriptor throughout the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        return Err(if error.kind() == ErrorKind::WouldBlock {
            SocketError::AlreadyRunning(path.display().to_string())
        } else {
            system("lock", path, error)
        });
    }
    Ok(SocketLock(file))
}

pub(super) fn claim_and_listen(
    path: &Path,
) -> Result<(SocketLock, tokio::net::UnixListener), SocketError> {
    let ownership = claim(path)?;
    Ok((ownership, bind(path)?))
}

/// Binds and listens. Must run inside a Tokio runtime.
pub fn listen(path: &Path) -> Result<tokio::net::UnixListener, SocketError> {
    prepare(path)?;
    bind(path)
}

fn bind(path: &Path) -> Result<tokio::net::UnixListener, SocketError> {
    clear_stale(path)?;
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)
        .map_err(|e| system("create a socket for", path, e))?;
    let address = SockAddr::unix(path).map_err(|e| system("address", path, e))?;
    socket.bind(&address).map_err(|error| {
        if error.kind() == ErrorKind::AddrInUse {
            SocketError::AlreadyRunning(path.display().to_string())
        } else {
            system("bind", path, error)
        }
    })?;
    // Nobody can connect before `listen`, so tightening the mode here leaves no window.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| system("restrict access to", path, e))?;
    socket
        .listen(16)
        .map_err(|e| system("listen on", path, e))?;
    socket
        .set_nonblocking(true)
        .map_err(|e| system("configure", path, e))?;
    let listener: std::os::unix::net::UnixListener = socket.into();
    tokio::net::UnixListener::from_std(listener).map_err(|e| system("register", path, e))
}

/// A peer that goes away mid-write must not kill the host app with SIGPIPE.
#[cfg(target_vendor = "apple")]
pub fn disable_sigpipe(stream: &tokio::net::UnixStream) {
    let on: libc::c_int = 1;
    // SAFETY: setsockopt on a valid fd with a correctly sized int option.
    unsafe {
        libc::setsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&on as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
    }
}

/// Removes the socket file if it is still a socket.
pub fn remove(path: &Path) {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
        let _ = std::fs::remove_file(path);
    }
}

/// A short private path for tests: `$TMPDIR` can be too long for a socket.
pub fn scratch_socket_path(tag: &str) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    PathBuf::from(format!("/tmp/tether-{tag}-{}/mcp.sock", &id[..12]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_long_paths() {
        let long = PathBuf::from(format!("/tmp/{}/mcp.sock", "x".repeat(100)));
        assert!(matches!(
            check_length(&long),
            Err(SocketError::PathTooLong { .. })
        ));
    }

    #[test]
    fn an_inherited_descriptor_does_not_extend_socket_ownership() {
        let path = scratch_socket_path("claim");
        let initial = claim(&path).unwrap();
        // A concurrent spawn can hold the same open file description until exec.
        let inherited = initial.0.try_clone().unwrap();
        assert!(matches!(claim(&path), Err(SocketError::AlreadyRunning(_))));
        drop(initial);
        // The constructor has written "off". Starting must be able to claim it now.
        let next = claim(&path);
        drop(inherited);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        next.unwrap();
    }

    #[tokio::test]
    async fn listens_privately_and_recovers_a_stale_socket() {
        let path = scratch_socket_path("sock");
        let (ownership, listener) = claim_and_listen(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let folder_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(folder_mode & 0o777, 0o700);

        // A live socket is not stolen.
        assert!(matches!(listen(&path), Err(SocketError::AlreadyRunning(_))));

        // Stop drops the listener before the last connections have drained. The
        // socket looks stale, but the host still owns it and its state file.
        drop(listener);
        assert!(matches!(
            claim_and_listen(&path),
            Err(SocketError::AlreadyRunning(_))
        ));
        assert!(path.exists());

        // A crash closes both handles but leaves the socket on disk.
        drop(ownership);
        let again = claim_and_listen(&path).unwrap();
        drop(again);

        // A regular file is left alone.
        remove(&path);
        std::fs::write(&path, b"not a socket").unwrap();
        assert!(matches!(listen(&path), Err(SocketError::NotASocket(_))));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
