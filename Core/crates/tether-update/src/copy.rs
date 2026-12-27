//! The private copy of the present version, which the services go back to, and the backup of a
//! hub's state.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use rustix::fs::Access;

use crate::state::Folder;
use crate::{Reason, Version};

/// A package holds well under a thousand files in a few hundred megabytes.
const PACKAGE: Bounds = Bounds {
    files: 20_000,
    bytes: 4 << 30,
};
/// A hub's builds and recordings may be many; the folder a person named decides what fits.
const HUB: Bounds = Bounds {
    files: 5_000_000,
    bytes: u64::MAX,
};
/// Free space an update leaves beside what it copies.
const SPARE: u64 = 1 << 30;
const DEPTH: usize = 64;

#[derive(Clone, Copy)]
struct Bounds {
    files: u64,
    bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Size {
    files: u64,
    bytes: u64,
}

enum Item {
    Folder,
    File,
    Link(PathBuf),
    /// A socket or a pipe: nothing a copy could hold.
    Other,
}

fn odd(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Whether a link at `depth` folders below the root stays inside of it.
fn stays_inside(target: &Path, depth: usize) -> bool {
    let mut level = depth;
    target.components().all(|part| match part {
        Component::Normal(_) => {
            level += 1;
            true
        }
        Component::CurDir => true,
        Component::ParentDir => level.checked_sub(1).map(|up| level = up).is_some(),
        Component::RootDir | Component::Prefix(_) => false,
    })
}

/// Calls `visit` with everything below `root`, a folder before what is in it.
fn walk(
    root: &Path,
    bounds: Bounds,
    visit: &mut dyn FnMut(&Path, &Item) -> io::Result<()>,
) -> io::Result<Size> {
    let mut size = Size::default();
    let mut folders = vec![(PathBuf::new(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder))? {
            let entry = entry?;
            let path = folder.join(entry.file_name());
            let metadata = entry.metadata()?;
            let kind = metadata.file_type();
            let item = if kind.is_dir() {
                if depth >= DEPTH {
                    return Err(odd("its folders are nested too deeply".into()));
                }
                folders.push((path.clone(), depth + 1));
                Item::Folder
            } else if kind.is_file() {
                size.bytes = size.bytes.saturating_add(metadata.len());
                Item::File
            } else if kind.is_symlink() {
                let target = fs::read_link(entry.path())?;
                if !stays_inside(&target, depth) {
                    return Err(odd(format!("{} leads out of it", path.display())));
                }
                Item::Link(target)
            } else {
                Item::Other
            };
            size.files += 1;
            if size.files > bounds.files || size.bytes > bounds.bytes {
                return Err(odd("it is larger than a copy may be".into()));
            }
            visit(&path, &item)?;
        }
    }
    Ok(size)
}

/// Copies what is below `from` into the new folder `to`, for this user only.
fn copy_all(from: &Path, to: &Path, bounds: Bounds) -> io::Result<Size> {
    DirBuilder::new().mode(0o700).create(to)?;
    walk(from, bounds, &mut |path, item| {
        let target = to.join(path);
        match item {
            Item::Folder => DirBuilder::new().mode(0o700).create(target),
            Item::File => {
                // On one APFS volume this shares the file's blocks.
                fs::copy(from.join(path), &target)?;
                let mode = fs::metadata(&target)?.permissions().mode();
                fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o700))
            }
            Item::Link(link) => std::os::unix::fs::symlink(link, target),
            Item::Other => Ok(()),
        }
    })
}

fn free(folder: &Path) -> io::Result<u64> {
    let found = rustix::fs::statvfs(folder)?;
    Ok(found.f_bavail.saturating_mul(found.f_frsize))
}

fn check_room(folder: &Path, bytes: u64) -> Result<(), (Reason, String)> {
    match free(folder) {
        Ok(free) if free < bytes.saturating_add(SPARE) => Err((
            Reason::InsufficientDisk,
            format!(
                "{} has {} MB free, and the copy needs {} MB with a gigabyte to spare.",
                folder.display(),
                free >> 20,
                bytes >> 20
            ),
        )),
        Ok(_) => Ok(()),
        Err(error) => Err((
            Reason::StateUnusable,
            format!(
                "Could not read the free space of {}: {error}",
                folder.display()
            ),
        )),
    }
}

/// Where the copy of `version` is.
pub fn place(folder: &Folder, version: Version) -> PathBuf {
    folder.previous().join(version.to_string())
}

/// The version of the copy `program` belongs to.
pub fn version_of(folder: &Folder, program: &Path) -> Option<Version> {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let inside = real(program);
    let rest = inside
        .strip_prefix(real(&folder.previous()))
        .or_else(|_| program.strip_prefix(folder.previous()))
        .ok()?;
    Version::parse(rest.components().next()?.as_os_str().to_str()?)
}

/// Only the executable belongs to a Linux release. The rest of ~/.local may include
/// unrelated programs and the update folder itself.
pub(crate) fn take_program(
    folder: &Folder,
    program: &Path,
    version: Version,
) -> Result<(), (Reason, String)> {
    let failed = |error: io::Error| (Reason::CopyFailed, error.to_string());
    let size = fs::metadata(program).map_err(failed)?.len();
    check_room(folder.path(), size.saturating_mul(2))?;
    let previous = folder.previous();
    remove_all(&previous).map_err(failed)?;
    let bin = place(folder, version).join("bin");
    DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&bin)
        .map_err(failed)?;
    let to = bin.join("tether-fleet");
    fs::copy(program, &to).map_err(failed)?;
    fs::set_permissions(to, fs::Permissions::from_mode(0o700)).map_err(failed)
}

/// Copies the package at `root` aside and removes any earlier copy, which no unit may use.
pub fn take(folder: &Folder, root: &Path, version: Version) -> Result<PathBuf, (Reason, String)> {
    let failed = |error: io::Error| {
        (
            Reason::CopyFailed,
            format!("Could not copy {}: {error}", root.display()),
        )
    };
    let previous = folder.previous();
    remove_all(&previous).map_err(failed)?;
    let size = walk(root, PACKAGE, &mut |_, _| Ok(())).map_err(failed)?;
    // The copy, and the new version beside the old one.
    check_room(folder.path(), size.bytes.saturating_mul(2))?;
    DirBuilder::new()
        .mode(0o700)
        .create(&previous)
        .map_err(failed)?;
    let partial = previous.join("partial");
    let copied = copy_all(root, &partial, PACKAGE).map_err(failed)?;
    let there = walk(&partial, PACKAGE, &mut |_, _| Ok(())).map_err(failed)?;
    if copied != size || there != size {
        return Err(failed(odd("it changed while it was copied".into())));
    }
    let place = place(folder, version);
    fs::rename(&partial, &place).map_err(failed)?;
    Ok(place)
}

fn remove_all(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn not_backed_up(state: &Path, to: &Path, why: &dyn std::fmt::Display) -> String {
    format!(
        "Could not back up {} to {}: {why}",
        state.display(),
        to.display()
    )
}

/// What already speaks against `back_up` while the hub still runs. A file that goes away
/// meanwhile says nothing; `back_up` looks again.
pub fn can_back_up(state: &Path, folder: &Path) -> Result<(), String> {
    let refused = |why: String| not_backed_up(state, folder, &why);
    rustix::fs::access(folder, Access::WRITE_OK | Access::EXEC_OK).map_err(|error| {
        refused(format!(
            "{error}. Name a folder you may write to with --backup."
        ))
    })?;
    if let (Ok(folder), Ok(state)) = (folder.canonicalize(), state.canonicalize())
        && folder.starts_with(state)
    {
        return Err(refused(
            "a copy cannot be inside what it copies. Name a folder outside it with --backup."
                .into(),
        ));
    }
    match walk(state, HUB, &mut |_, _| Ok(())) {
        Ok(size) => check_room(folder, size.bytes).map_err(|(_, why)| {
            refused(format!(
                "{why} Free some space there or name another folder with --backup."
            ))
        }),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => Err(refused(format!(
            "{error}. Put that right in the state folder, then update again."
        ))),
        Err(_) => Ok(()),
    }
}

/// Copies the state folder of a stopped hub to the new folder `to`.
pub fn back_up(state: &Path, to: &Path) -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| not_backed_up(state, to, error);
    let parent = to.parent().ok_or_else(|| failed(&"it has no folder"))?;
    let size = walk(state, HUB, &mut |_, _| Ok(())).map_err(|error| failed(&error))?;
    check_room(parent, size.bytes).map_err(|(_, why)| failed(&why))?;
    let mut name = to.as_os_str().to_owned();
    name.push(".partial");
    let partial = PathBuf::from(name);
    if to.exists() || partial.exists() {
        return Err(failed(&"something is there already"));
    }
    let done = copy_all(state, &partial, HUB).and_then(|copied| {
        let there = walk(&partial, HUB, &mut |_, _| Ok(()))?;
        // Sockets are left out, so only the bytes compare.
        if copied.bytes != size.bytes || there.bytes != size.bytes {
            return Err(odd("it changed while it was copied".into()));
        }
        fs::rename(&partial, to)
    });
    done.map_err(|error| {
        let _ = remove_all(&partial);
        failed(&error)
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn package(root: &Path, says: &str) {
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("web/assets")).unwrap();
        fs::write(root.join("bin/tether"), says).unwrap();
        fs::set_permissions(root.join("bin/tether"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("web/assets/a.js"), "a").unwrap();
        symlink("assets/a.js", root.join("web/a.js")).unwrap();
    }

    #[test]
    fn one_complete_private_copy_is_kept() {
        let place = tempfile::tempdir().unwrap();
        let folder = Folder::at(place.path().join("Update"));
        folder.open().unwrap();
        let root = place.path().join("package");
        package(&root, "old");
        let first = take(&folder, &root, version("0.7.0")).unwrap();
        assert_eq!(fs::read_to_string(first.join("bin/tether")).unwrap(), "old");
        assert_eq!(fs::read_to_string(first.join("web/a.js")).unwrap(), "a");
        let mode = |path: &str| fs::metadata(first.join(path)).unwrap().permissions().mode();
        assert_eq!(mode("bin/tether") & 0o777, 0o700);
        assert_eq!(mode("web/assets/a.js") & 0o777, 0o600);
        assert_eq!(
            version_of(&folder, &first.join("bin/tether")),
            Some(version("0.7.0"))
        );
        assert_eq!(version_of(&folder, &root.join("bin/tether")), None);

        fs::write(root.join("bin/tether"), "new").unwrap();
        let second = take(&folder, &root, version("0.8.0")).unwrap();
        assert_eq!(
            fs::read_to_string(second.join("bin/tether")).unwrap(),
            "new"
        );
        assert_eq!(fs::read_dir(folder.previous()).unwrap().count(), 1);
    }

    #[test]
    fn a_package_that_leads_elsewhere_is_not_copied() {
        for target in ["/etc", "../../outside", "assets/../../../x"] {
            let place = tempfile::tempdir().unwrap();
            let folder = Folder::at(place.path().join("Update"));
            folder.open().unwrap();
            let root = place.path().join("package");
            package(&root, "old");
            symlink(target, root.join("web/odd")).unwrap();
            let (reason, _) = take(&folder, &root, version("0.7.0")).unwrap_err();
            assert_eq!(reason, Reason::CopyFailed, "{target}");
        }
    }

    #[test]
    fn a_backup_holds_the_state_and_leaves_the_socket_out() {
        let place = tempfile::tempdir().unwrap();
        let state = place.path().join("hub");
        fs::create_dir_all(state.join("builds")).unwrap();
        fs::write(state.join("hub.json"), "{}").unwrap();
        fs::write(state.join("builds/one"), "build").unwrap();
        let _socket = UnixListener::bind(state.join("hub.sock")).unwrap();
        let to = place.path().join("backup");
        back_up(&state, &to).unwrap();
        assert_eq!(fs::read_to_string(to.join("builds/one")).unwrap(), "build");
        assert!(!to.join("hub.sock").exists());
        // One that is there already is never written over.
        fs::write(state.join("hub.json"), "{\"a\":1}").unwrap();
        assert!(back_up(&state, &to).is_err());
        assert_eq!(fs::read_to_string(to.join("hub.json")).unwrap(), "{}");
        assert!(!place.path().join("backup.partial").exists());
    }

    /// A hub's state with one build, and an empty folder beside it whose name begins alike.
    fn state_and_folder(place: &Path) -> (PathBuf, PathBuf) {
        let state = place.join("hub");
        fs::create_dir_all(state.join("builds")).unwrap();
        fs::write(state.join("builds/one"), "build").unwrap();
        let folder = place.join("hub-backups");
        fs::create_dir(&folder).unwrap();
        (state, folder)
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_folder_that_can_take_the_backup_passes_and_is_left_empty() {
        let place = tempfile::tempdir().unwrap();
        let (state, folder) = state_and_folder(place.path());
        let _socket = UnixListener::bind(state.join("hub.sock")).unwrap();
        can_back_up(&state, &folder).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_that_may_not_be_written_is_refused() {
        if rustix::process::geteuid().is_root() {
            eprintln!("Root may write everywhere.");
            return;
        }
        let place = tempfile::tempdir().unwrap();
        let (state, folder) = state_and_folder(place.path());
        mode(&folder, 0o500);
        let why = can_back_up(&state, &folder).unwrap_err();
        assert!(why.contains("Name a folder you may write to"), "{why}");
    }

    #[test]
    fn a_folder_inside_the_state_is_refused() {
        let place = tempfile::tempdir().unwrap();
        let (state, _) = state_and_folder(place.path());
        let link = place.path().join("elsewhere");
        symlink(state.join("builds"), &link).unwrap();
        for folder in [state.clone(), state.join("builds"), link] {
            let why = can_back_up(&state, &folder).unwrap_err();
            assert!(why.contains("inside what it copies"), "{why}");
        }
    }

    #[test]
    fn a_state_that_leads_elsewhere_or_does_not_fit_is_refused() {
        let place = tempfile::tempdir().unwrap();
        let (state, folder) = state_and_folder(place.path());
        symlink("../hub-backups", state.join("out")).unwrap();
        let why = can_back_up(&state, &folder).unwrap_err();
        assert!(why.contains("out leads out of it"), "{why}");
        fs::remove_file(state.join("out")).unwrap();

        // Sparse: it takes no room here, and more than any disk has as a copy.
        let large = fs::File::create(state.join("builds/large")).unwrap();
        large.set_len(8 << 40).unwrap();
        let why = can_back_up(&state, &folder).unwrap_err();
        assert!(why.contains("MB free"), "{why}");
        assert!(why.contains("name another folder"), "{why}");
    }

    #[test]
    fn a_state_that_cannot_be_read_through_is_left_to_the_backup() {
        let place = tempfile::tempdir().unwrap();
        let (state, folder) = state_and_folder(place.path());
        // Gone by the time it is listed.
        can_back_up(&place.path().join("gone"), &folder).unwrap();
        if rustix::process::geteuid().is_root() {
            eprintln!("Root may read everything.");
            return;
        }
        // Its file is listed, and cannot be looked at.
        mode(&state.join("builds"), 0o600);
        let found = can_back_up(&state, &folder);
        mode(&state.join("builds"), 0o700);
        found.unwrap();
    }
}
