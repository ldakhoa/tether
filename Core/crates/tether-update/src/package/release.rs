//! The universal archive made by Tools/tether-distribution/linux-package.sh. The hub can
//! name only a release version. Select the native worker locally and check it before draining.
//!
//! The release's `SHA256SUMS` names the archive, and `SHA256SUMS.sig` is its Ed25519
//! signature, made at release time with the key that also signs the Mac app's updates. The
//! private half of that key is never on GitHub, so whoever can change a release's files
//! there still cannot make this program install theirs.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::read::GzDecoder;
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tether_components::run::new_program_version;

use crate::{Reason, Version, state::Folder};

const RELEASES: &str = "https://github.com/ldakhoa/tether/releases";
const SUMS: &str = "SHA256SUMS";
const SIGNATURE: &str = "SHA256SUMS.sig";
const LIST_BYTES: usize = 4096;
const SIGNATURE_BYTES: usize = 256;
/// The public half of the key releases are signed with, in base64: TETHER_UPDATE_PUBLIC_KEY
/// in Project.swift, which the Mac app checks its own updates against.
pub const PUBLIC_KEY: &str = "u2mofIntiagzWv8QYnaXyqE+GVRIohCbhFcfOeJA2ec=";
const ARCHIVE_BYTES: usize = 128 << 20;
const PROGRAM_BYTES: u64 = 256 << 20;
const UNPACKED_BYTES: u64 = 512 << 20;

type Download<'a> = &'a dyn Fn(&str, usize) -> Option<Vec<u8>>;

fn member(arch: &str) -> Result<&'static str, Reason> {
    match arch {
        "x86_64" => Ok("x64/bin/tether-fleet"),
        "aarch64" => Ok("arm64/bin/tether-fleet"),
        _ => Err(Reason::UnknownInstall),
    }
}

/// Reject a repeated or ambiguous Linux archive name.
fn entry(list: &[u8]) -> Result<(Version, String), Reason> {
    let list = std::str::from_utf8(list).map_err(|_| Reason::InvalidRelease)?;
    let mut found = None;
    for line in list.lines() {
        let (hash, name) = line.split_once("  ").ok_or(Reason::InvalidRelease)?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Reason::InvalidRelease);
        }
        if let Some(version) = name.strip_suffix("-linux.tar.gz") {
            let version = version
                .strip_prefix("tether-")
                .and_then(Version::parse)
                .ok_or(Reason::InvalidRelease)?;
            if found.replace((version, hash.to_lowercase())).is_some() {
                return Err(Reason::InvalidRelease);
            }
        }
    }
    found.ok_or(Reason::VersionUnavailable)
}

#[cfg(not(test))]
fn public_key() -> Vec<u8> {
    STANDARD.decode(PUBLIC_KEY).unwrap_or_default()
}

/// Tests sign their releases with a key of their own.
#[cfg(test)]
fn public_key() -> Vec<u8> {
    tests::public_key()
}

/// True when `signature`, the text of `SHA256SUMS.sig`, is the release key's signature of
/// `list`: 64 bytes in base64 on one line.
fn signed(list: &[u8], signature: &[u8], key: &[u8]) -> bool {
    let Ok(signature) = std::str::from_utf8(signature) else {
        return false;
    };
    let Ok(signature) = STANDARD.decode(signature.trim_end_matches(['\r', '\n'])) else {
        return false;
    };
    UnparsedPublicKey::new(&ED25519, key)
        .verify(list, &signature)
        .is_ok()
}

/// True when `signature` (the text of a `.sig` file: base64 on one line) is the release
/// key's signature of `bytes`. For checking a signature before it is added to a release.
pub fn signed_by_release_key(bytes: &[u8], signature: &[u8]) -> bool {
    STANDARD
        .decode(PUBLIC_KEY)
        .is_ok_and(|key| signed(bytes, signature, &key))
}

/// The checksums of the release at `base`, once their signature has been checked. A release
/// whose signature has not been added yet is not there to install.
fn list(base: &str, download: Download) -> Result<Vec<u8>, Reason> {
    let list = download(&format!("{base}/{SUMS}"), LIST_BYTES).ok_or(Reason::ReleaseUnavailable)?;
    let signature = download(&format!("{base}/{SIGNATURE}"), SIGNATURE_BYTES)
        .ok_or(Reason::ReleaseUnavailable)?;
    if !signed(&list, &signature, &public_key()) {
        return Err(Reason::InvalidRelease);
    }
    Ok(list)
}

pub fn newest(download: Download) -> Result<Version, Reason> {
    member(std::env::consts::ARCH)?;
    let list = list(&format!("{RELEASES}/latest/download"), download)?;
    entry(&list).map(|(version, _)| version)
}

/// Never unpack paths or follow links. Only the exact native program can be staged,
/// never the shell launcher in bin/. Bound the whole stream including skipped files.
fn program(archive: &[u8], member: &str) -> Option<Vec<u8>> {
    let decoded = GzDecoder::new(archive).take(UNPACKED_BYTES + 1);
    let mut tar = tar::Archive::new(decoded);
    let mut found = None;
    for item in tar.entries().ok()?.raw(true) {
        let mut item = item.ok()?;
        let kind = item.header().entry_type();
        let path = item.path_bytes();
        let name = std::str::from_utf8(&path).ok()?;
        if name == member {
            if found.is_some() || !kind.is_file() || !(1..=PROGRAM_BYTES).contains(&item.size()) {
                return None;
            }
            let mut bytes = Vec::new();
            item.read_to_end(&mut bytes).ok()?;
            if bytes.len() as u64 != item.size() {
                return None;
            }
            found = Some(bytes);
        } else if !companion(name, kind, item.link_name_bytes().as_deref()) {
            return None;
        }
    }
    let mut decoded = tar.into_inner();
    std::io::copy(&mut decoded, &mut std::io::sink()).ok()?;
    if decoded.limit() == 0 {
        return None;
    }
    found
}

fn companion(name: &str, kind: tar::EntryType, link: Option<&[u8]>) -> bool {
    let name = if kind.is_dir() {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    if name.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return false;
    }
    if kind.is_dir() {
        return matches!(
            name,
            "bin" | "web" | "x64" | "arm64" | "x64/bin" | "arm64/bin"
        ) || name.starts_with("web/");
    }
    if kind.is_symlink() {
        return matches!(name, "x64/web" | "arm64/web") && link == Some(b"../web");
    }
    if !kind.is_file() {
        return false;
    }
    match name.split_once('/') {
        None => name == "LICENSE",
        Some(("web", _)) => true,
        Some(("bin", "tether-hub" | "tether-fleet")) => true,
        Some((
            "x64" | "arm64",
            "bin/tether-hub" | "bin/tether-fleet" | "RUST-NOTICES.txt" | "FLEET-NOTICES.txt",
        )) => true,
        _ => false,
    }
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
    let member = member(arch)?;
    let name = format!("tether-{version}-linux.tar.gz");
    let base = format!("{RELEASES}/download/v{version}");
    let list = list(&base, download)?;
    let (offered, hash) = entry(&list)?;
    if offered != version {
        return Err(Reason::InvalidRelease);
    }
    let archive =
        download(&format!("{base}/{name}"), ARCHIVE_BYTES).ok_or(Reason::ReleaseUnavailable)?;
    if format!("{:x}", Sha256::digest(&archive)) != hash {
        return Err(Reason::InvalidRelease);
    }
    let bytes = program(&archive, member).ok_or(Reason::InvalidRelease)?;
    let path = staged(folder);
    replace(&path, &bytes)?;
    let answer = new_program_version(&path, folder.path());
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
