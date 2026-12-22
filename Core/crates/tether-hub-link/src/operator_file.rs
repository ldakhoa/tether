//! Files the person who runs a program wrote for it: settings, keys and service tokens.
//!
//! The file is opened once and everything is checked on what was opened, so that nobody can put
//! another file in its place between the check and the reading. Links, devices and files another
//! account owns or can change are refused, and no more than the limit is read.

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use rustix::fs::OFlags;
use rustix::io::Errno;

/// Why a file was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The path is relative, or the file cannot be opened or read.
    Unreadable,
    /// A link, a folder, a device, or a file over the limit.
    Kind,
    /// It belongs to someone other than the program's user and root.
    Owner,
    /// Other accounts can change it or, for a private file, read it.
    Open,
}

/// Whether a program running as `user` takes a file of `owner`.
fn trusted_owner(owner: u32, user: u32) -> bool {
    owner == user || owner == 0
}

/// Reads the file at the absolute `path`, of at most `limit` bytes; a `private` one must be
/// closed to every other account.
pub fn read(path: &Path, private: bool, limit: u64) -> Result<Vec<u8>, Refused> {
    if !path.is_absolute() {
        return Err(Refused::Unreadable);
    }
    // Without blocking, or opening a pipe would wait for its writer.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(Errno::LOOP.raw_os_error()) {
                Refused::Kind
            } else {
                Refused::Unreadable
            }
        })?;
    let metadata = file.metadata().map_err(|_| Refused::Unreadable)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(Refused::Kind);
    }
    if !trusted_owner(metadata.uid(), rustix::process::geteuid().as_raw()) {
        return Err(Refused::Owner);
    }
    let closed = if private { 0o077 } else { 0o022 };
    if metadata.mode() & closed != 0 {
        return Err(Refused::Open);
    }
    let mut bytes = Vec::new();
    // It may have grown since.
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Unreadable)?;
    if bytes.len() as u64 > limit {
        return Err(Refused::Kind);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn reads_a_private_file_and_refuses_links_folders_open_modes_and_large_files() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("settings.json");
        std::fs::write(&file, b"four").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o600);
        assert_eq!(read(&file, true, 4).unwrap(), b"four");
        assert_eq!(read(&file, true, 3), Err(Refused::Kind));
        let link = folder.path().join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(read(&link, true, 4), Err(Refused::Kind));
        assert_eq!(read(folder.path(), true, 4096), Err(Refused::Kind));
        assert_eq!(
            read(&folder.path().join("none"), true, 4),
            Err(Refused::Unreadable)
        );
        assert_eq!(
            read(Path::new("settings.json"), true, 4),
            Err(Refused::Unreadable)
        );
        // Readable by others is fine unless the file is private; writable by others never is.
        mode(0o644);
        assert_eq!(read(&file, true, 4), Err(Refused::Open));
        assert_eq!(read(&file, false, 4).unwrap(), b"four");
        mode(0o620);
        assert_eq!(read(&file, false, 4), Err(Refused::Open));
    }

    #[test]
    fn takes_files_of_the_program_s_user_and_root_only() {
        assert!(trusted_owner(501, 501));
        assert!(trusted_owner(0, 501));
        assert!(!trusted_owner(502, 501));
        assert!(!trusted_owner(501, 0));
    }
}
