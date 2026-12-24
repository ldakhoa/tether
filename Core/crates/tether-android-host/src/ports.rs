//! The ports an emulator listens on, and how a worker picks them.
//!
//! A port counts as taken when something answers on it, not when binding it fails: on macOS a
//! bind with `SO_REUSEADDR` succeeds next to a listener on the wildcard address, so a bind test
//! would hand out a port the emulator then cannot use. Workers of one user on one machine also
//! reserve their ports through lock files in a shared folder, held until their emulator is gone,
//! so two workers that check at the same moment never pick the same pair.

use std::fs::{File, OpenOptions, TryLockError};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::HostError;

/// Console ports of worker emulators. The usual ports 5554–5585 are left alone, so an adb server
/// of someone else on this machine never finds the worker's emulators by scanning them.
pub const CONSOLE_PORTS: RangeInclusive<u16> = 5600..=5680;
/// The ports the emulator and adb scan by default; never used for gRPC.
const USUAL_PORTS: RangeInclusive<u16> = 5554..=5585;

/// A port nothing listens on right now, for a test server. Another program could take it before
/// the caller does.
pub fn free_loopback_port() -> Result<u16, HostError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(listener.local_addr()?.port())
}

/// Whether something answers on `port` of the loopback interface, over IPv4 or IPv6.
pub fn answers(port: u16) -> bool {
    let limit = Duration::from_millis(300);
    [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ]
    .iter()
    .any(|address| TcpStream::connect_timeout(address, limit).is_ok())
}

/// Whether nothing answers on `port`.
pub fn is_free(port: u16) -> bool {
    !answers(port)
}

/// The folder where workers of this user reserve ports: `/tmp/tether-android-<uid>`, the same for
/// every worker folder, private to the user.
pub fn shared_folder() -> PathBuf {
    // SAFETY: `geteuid` reads a process attribute.
    let user = unsafe { libc::geteuid() };
    PathBuf::from(format!("/tmp/tether-android-{user}"))
}

/// The ports of one emulator, reserved until this value is dropped.
#[derive(Debug)]
pub struct Reservation {
    pub console: u16,
    pub grpc: u16,
    /// Where the emulator reaches its own modem. It connects there itself, so an emulator that
    /// may not connect to this machine needs to know the port beforehand.
    pub modem: u16,
    locks: [File; 3],
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // A concurrent spawn can hold copies until exec. Closing our descriptors
        // alone would leave the ports locked after the worker gave them up.
        for lock in &self.locks {
            let _ = lock.unlock();
        }
    }
}

impl Reservation {
    pub fn adb(&self) -> u16 {
        self.console + 1
    }

    pub fn all(&self) -> [u16; 3] {
        [self.console, self.adb(), self.grpc]
    }
}

/// Reserves a console port from `consoles` whose adb port is free too, and a gRPC port from
/// `console + 3000` on (every second port up to 100 above), outside every console range. The modem
/// gets `console + 4000`.
pub fn reserve(
    folder: &Path,
    consoles: RangeInclusive<u16>,
    grpc: Option<u16>,
) -> Result<Reservation, HostError> {
    crate::world::private_folder(folder)?;
    let candidates: Vec<u16> = consoles.clone().step_by(2).collect();
    let reserved = |port: u16| {
        consoles.contains(&port)
            || consoles.contains(&port.saturating_sub(1))
            || CONSOLE_PORTS.contains(&port)
            || USUAL_PORTS.contains(&port)
    };
    for console in candidates {
        let Some(console_lock) = take(folder, console)? else {
            continue;
        };
        if !(is_free(console) && is_free(console + 1)) {
            continue;
        }
        let modem = console.saturating_add(4000);
        let Some(modem_lock) = take(folder, modem)? else {
            continue;
        };
        if grpc == Some(modem) || !is_free(modem) {
            continue;
        }
        let base = grpc.unwrap_or(console.saturating_add(3000));
        let choices: Vec<u16> = match grpc {
            Some(port) => vec![port],
            None => (base..=base.saturating_add(100)).step_by(2).collect(),
        };
        for port in choices {
            if reserved(port) {
                continue;
            }
            let Some(grpc_lock) = take(folder, port)? else {
                continue;
            };
            if is_free(port) {
                return Ok(Reservation {
                    console,
                    grpc: port,
                    modem,
                    locks: [console_lock, grpc_lock, modem_lock],
                });
            }
        }
        if grpc.is_some() {
            return Err(HostError::Setup(format!(
                "The gRPC port {base} is taken or inside a console port range."
            )));
        }
    }
    Err(HostError::Setup(format!(
        "No emulator console and adb port pair from {} to {} is free.",
        consoles.start(),
        consoles.end().saturating_add(1)
    )))
}

/// Takes the lock file of `port`, or says that another worker holds it.
fn take(folder: &Path, port: u16) -> Result<Option<File>, HostError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(folder.join(format!("port-{port}.lock")))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("ports");
        (dir, folder)
    }

    #[test]
    fn a_port_with_a_wildcard_listener_is_taken() {
        // A bind test passes here on macOS (SO_REUSEADDR beside a wildcard listener); a
        // connection does not.
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(!is_free(port));
        drop(listener);
        // A program that another test starts at this moment has a copy of the listener until it
        // runs.
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !is_free(port) {
            assert!(std::time::Instant::now() < until, "{port} still answers");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn skips_a_console_port_something_answers_on() {
        let (_dir, folder) = folder();
        let first = reserve(&folder, CONSOLE_PORTS, None).unwrap();
        let console = first.console;
        drop(first);
        let _taken = TcpListener::bind((Ipv4Addr::LOCALHOST, console)).unwrap();
        let next = reserve(&folder, CONSOLE_PORTS, None).unwrap();
        assert_ne!(next.console, console);
        assert!(next.console.is_multiple_of(2) && CONSOLE_PORTS.contains(&next.console));
    }

    #[test]
    fn two_workers_never_get_the_same_ports() {
        let (_dir, folder) = folder();
        // Ports of this test's own: the others look at and take ports of this machine meanwhile.
        let consoles = 5660..=5680;
        let first = reserve(&folder, consoles.clone(), None).unwrap();
        let second = reserve(&folder, consoles.clone(), None).unwrap();
        assert_ne!(first.console, second.console);
        assert_ne!(first.grpc, second.grpc);
        assert_ne!(first.modem, second.modem);
        // Keep a copy of each descriptor as a child would between fork and exec.
        let _inherited = first.locks.each_ref().map(|lock| lock.try_clone().unwrap());
        let ports = first.all();
        drop(first);
        let next = reserve(&folder, consoles, None).unwrap();
        assert_eq!(next.all(), ports);
    }

    #[test]
    fn the_grpc_port_stays_out_of_every_console_range() {
        let (_dir, folder) = folder();
        let reservation = reserve(&folder, CONSOLE_PORTS, None).unwrap();
        assert!(reservation.grpc >= reservation.console + 3000);
        for port in [5555, 5600, 5601, 5681] {
            assert!(
                reserve(&folder, CONSOLE_PORTS, Some(port)).is_err(),
                "{port}"
            );
        }
    }
}
