//! The Linux archive made by Tools/tether-distribution/linux-programs.sh. A machine chooses
//! the repository, the asset for its own processor and the files it will read. The hub can
//! name only a release version. Check everything before taking any worker out of service.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tether_components::Cancel;
use tether_components::run::{Patience, query};

use crate::{Reason, Version, state::Folder};

const RELEASES: &str = "https://github.com/ldakhoa/tether/releases";
const SUMS: &str = "SHA256SUMS";
const LIST_BYTES: usize = 4096;
const ARCHIVE_BYTES: usize = 128 << 20;
const PROGRAM_BYTES: u64 = 256 << 20;
const PROGRAM: &[u8] = b"bin/tether-fleet";

type Download<'a> = &'a dyn Fn(&str, usize) -> Option<Vec<u8>>;

fn suffix(arch: &str) -> Result<String, Reason> {
    match arch {
        "x86_64" | "aarch64" => Ok(format!("-{arch}-unknown-linux-musl.tar.gz")),
        _ => Err(Reason::UnknownInstall),
    }
}

/// The one entry of this architecture in the release. Reject a repeated or ambiguous name.
fn entry(list: &[u8], arch: &str) -> Result<(Version, String), Reason> {
    let suffix = suffix(arch)?;
    let list = std::str::from_utf8(list).map_err(|_| Reason::InvalidRelease)?;
    let mut found = None;
    for line in list.lines() {
        let (hash, name) = line.split_once("  ").ok_or(Reason::InvalidRelease)?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reason::InvalidRelease);
        }
        if let Some(version) = name.strip_suffix(&suffix) {
            let version = version
                .strip_prefix("tether-fleet-")
                .and_then(Version::parse)
                .ok_or(Reason::InvalidRelease)?;
            if found.replace((version, hash.to_lowercase())).is_some() {
                return Err(Reason::InvalidRelease);
            }
        }
    }
    found.ok_or(Reason::VersionUnavailable)
}

pub fn newest(download: Download) -> Result<Version, Reason> {
    let url = format!("{RELEASES}/latest/download/{SUMS}");
    let list = download(&url, LIST_BYTES).ok_or(Reason::ReleaseUnavailable)?;
    entry(&list, std::env::consts::ARCH).map(|(version, _)| version)
}

/// Never unpack archive paths onto the machine. Read the single regular program and ignore
/// the two notices. Limit the uncompressed stream too, including skipped entries.
fn program(archive: &[u8]) -> Option<Vec<u8>> {
    let decoded = GzDecoder::new(archive).take(PROGRAM_BYTES + (8 << 20));
    let mut tar = tar::Archive::new(decoded);
    let mut found = None;
    for item in tar.entries().ok()?.raw(true) {
        let mut item = item.ok()?;
        if !item.header().entry_type().is_file() {
            return None;
        }
        match item.path_bytes().as_ref() {
            PROGRAM if found.is_none() && (1..=PROGRAM_BYTES).contains(&item.size()) => {
                let mut bytes = Vec::new();
                item.read_to_end(&mut bytes).ok()?;
                if bytes.len() as u64 != item.size() {
                    return None;
                }
                found = Some(bytes);
            }
            b"LICENSE" | b"RUST-NOTICES.txt" => {}
            _ => return None,
        }
    }
    found
}

pub(super) fn staged(folder: &Folder) -> PathBuf {
    folder.path().join("tether-fleet.next")
}

/// Write a fresh file beside its destination, then replace the name atomically. An open
/// copy of the old program may still be running.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), Reason> {
    let parent = path.parent().ok_or(Reason::UnknownInstall)?;
    let mut new = NamedTempFile::new_in(parent).map_err(|_| Reason::InstallFailed)?;
    new.write_all(bytes).map_err(|_| Reason::InstallFailed)?;
    new.as_file()
        .set_permissions(fs::Permissions::from_mode(0o700))
        .and_then(|()| new.as_file().sync_all())
        .map_err(|_| Reason::InstallFailed)?;
    new.persist(path).map_err(|_| Reason::InstallFailed)?;
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| Reason::InstallFailed)
}

/// Keep the program in the private update folder until all workers have drained. Its digest
/// travels with the update state so a restart can verify it again.
pub fn stage(
    folder: &Folder,
    version: Version,
    arch: &str,
    download: Download,
) -> Result<[u8; 32], Reason> {
    let name = format!("tether-fleet-{version}{}", suffix(arch)?);
    let base = format!("{RELEASES}/download/v{version}");
    let list = download(&format!("{base}/{SUMS}"), LIST_BYTES).ok_or(Reason::ReleaseUnavailable)?;
    let (offered, hash) = entry(&list, arch)?;
    if offered != version {
        return Err(Reason::InvalidRelease);
    }
    let archive =
        download(&format!("{base}/{name}"), ARCHIVE_BYTES).ok_or(Reason::ReleaseUnavailable)?;
    if format!("{:x}", Sha256::digest(&archive)) != hash {
        return Err(Reason::InvalidRelease);
    }
    let bytes = program(&archive).ok_or(Reason::InvalidRelease)?;
    let path = staged(folder);
    replace(&path, &bytes)?;
    // Use the same time and output bounds as for a release lookup. A broken executable
    // must not keep the machine waiting indefinitely, or see the service's environment.
    let mut command = Command::new(&path);
    command
        .arg("--version")
        .env_clear()
        .current_dir(folder.path());
    let answer = query(
        Some(command),
        1024,
        &Patience::new(&Cancel::default(), Duration::ZERO),
    );
    if answer.as_deref() != Some(format!("tether-fleet {version}\n").as_bytes()) {
        let _ = fs::remove_file(path);
        return Err(Reason::InvalidRelease);
    }
    Ok(Sha256::digest(&bytes).into())
}

pub fn install(folder: &Folder, destination: &Path, digest: [u8; 32]) -> Result<(), Reason> {
    let path = staged(folder);
    let mut bytes = Vec::new();
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .and_then(|file| file.take(PROGRAM_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| Reason::InvalidRelease)?;
    if bytes.len() as u64 > PROGRAM_BYTES || Sha256::digest(&bytes)[..] != digest {
        return Err(Reason::InvalidRelease);
    }
    replace(destination, &bytes)?;
    let _ = fs::remove_file(path);
    Ok(())
}

#[cfg(test)]
mod tests;
