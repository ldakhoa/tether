//! Private files written atomically without following links, and the checks `doctor` makes on
//! the files and folders a service uses.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The user this process runs as.
pub fn current_user() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

/// Makes `folder` (and missing parents) with mode 0700 for the new ones. Refuses a link or a
/// folder that belongs to someone else.
pub fn private_folder(folder: &Path) -> Result<(), String> {
    match fs::symlink_metadata(folder) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(format!(
            "{} is a link. Tether writes its service files only into a real folder.",
            folder.display()
        )),
        Ok(metadata) if !metadata.is_dir() => Err(format!("{} is not a folder.", folder.display())),
        Ok(metadata) if metadata.uid() != current_user() => {
            Err(format!("{} belongs to another user.", folder.display()))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .map_err(|error| format!("Could not create {}: {error}", folder.display())),
        Err(error) => Err(format!("Could not read {}: {error}", folder.display())),
    }
}

/// Reads a file without following a link. `Ok(None)` when there is none; an error for a link,
/// something that is not a regular file, or a file of another user.
pub fn read_own(path: &Path, limit: u64) -> Result<Option<String>, String> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(format!(
                "{} is a link. Tether never follows a link to a service file; remove it and run the command again.",
                path.display()
            ));
        }
        Err(error) => return Err(format!("Could not read {}: {error}", path.display())),
    };
    let metadata = file
        .metadata()
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file.", path.display()));
    }
    if metadata.uid() != current_user() {
        return Err(format!("{} belongs to another user.", path.display()));
    }
    let mut text = String::new();
    file.take(limit)
        .read_to_string(&mut text)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    Ok(Some(text))
}

/// Writes `text` to `path` with mode 0600, atomically: a new file beside it, synced, then renamed
/// over it. A link at `path` is replaced, never followed.
pub fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let folder = path
        .parent()
        .ok_or_else(|| format!("{} has no folder.", path.display()))?;
    let name = path
        .file_name()
        .ok_or_else(|| format!("{} has no file name.", path.display()))?;
    let temporary = folder.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let write = || -> io::Result<()> {
        let _ = fs::remove_file(&temporary);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    };
    write().map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("Could not write {}: {error}", path.display())
    })
}

/// Removes a file without following a link; a missing file is fine.
pub fn remove(path: &Path) -> Result<bool, String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("Could not remove {}: {error}", path.display())),
    }
}

/// What is wrong with a private file or folder, for `doctor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Others may read or write it: its mode, and the mode it should have.
    Loose { mode: u32, wanted: u32 },
    /// It belongs to another user.
    Owner,
    /// It is a link.
    Link,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loose { mode, wanted } => write!(
                formatter,
                "is open to others (mode {mode:o}; it should be {wanted:o})"
            ),
            Self::Owner => formatter.write_str("belongs to another user"),
            Self::Link => formatter.write_str("is a link"),
        }
    }
}

/// Checks that `path` is the user's own, not a link, and open to nobody else. `None` when it is
/// fine or missing.
pub fn inspect(path: &Path, folder: bool) -> Option<Problem> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if metadata.file_type().is_symlink() {
        return Some(Problem::Link);
    }
    if metadata.uid() != current_user() {
        return Some(Problem::Owner);
    }
    let mode = metadata.mode() & 0o7777;
    let wanted = if folder { 0o700 } else { 0o600 };
    (mode & 0o077 != 0).then_some(Problem::Loose { mode, wanted })
}

/// Repairs a [`Problem::Loose`]: sets the wanted mode on `path` alone, never following a link,
/// never into a folder, and only for the user's own.
pub fn tighten(path: &Path, folder: bool) -> Result<(), String> {
    match inspect(path, folder) {
        Some(Problem::Loose { wanted, .. }) => {
            // Open without following a link, then change the mode of what was opened.
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(
                    libc::O_NOFOLLOW
                        | libc::O_NONBLOCK
                        | if folder { libc::O_DIRECTORY } else { 0 },
                )
                .open(path)
                .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
            let metadata = file
                .metadata()
                .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
            if metadata.uid() != current_user() {
                return Err(format!("{} belongs to another user.", path.display()));
            }
            file.set_permissions(fs::Permissions::from_mode(wanted))
                .map_err(|error| format!("Could not change {}: {error}", path.display()))
        }
        Some(Problem::Link) => Err(format!(
            "{} is a link; Tether does not change it.",
            path.display()
        )),
        Some(Problem::Owner) => Err(format!(
            "{} belongs to another user; Tether does not change it.",
            path.display()
        )),
        None => Ok(()),
    }
}

/// The path a person sees: the home folder as `~`.
pub fn shown(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The path as text for a unit or a command line; refuses one that is not UTF-8 rather than
/// writing a changed path.
pub fn text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| {
        format!(
            "{} is not valid UTF-8; a service needs a path it can write exactly.",
            path.display()
        )
    })
}

/// `~/x` and `~` as the home folder, a relative path against `current`.
pub fn absolute(path: &str, home: &Path, current: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        current.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_private_files_atomically_and_never_through_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("unit.plist");
        write_private(&path, "one").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        write_private(&path, "two").unwrap();
        assert_eq!(read_own(&path, 1024).unwrap().as_deref(), Some("two"));

        let target = folder.path().join("elsewhere");
        fs::write(&target, "keep").unwrap();
        let link = folder.path().join("linked.plist");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(read_own(&link, 1024).unwrap_err().contains("is a link"));
        write_private(&link, "new").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(read_own(&folder.path().join("missing"), 10).unwrap(), None);
        // No temporary file stays behind.
        let names: Vec<_> = fs::read_dir(folder.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn finds_and_tightens_loose_files_but_never_through_links() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("state");
        fs::create_dir(&state).unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            inspect(&state, true),
            Some(Problem::Loose {
                mode: 0o755,
                wanted: 0o700
            })
        );
        tighten(&state, true).unwrap();
        assert_eq!(inspect(&state, true), None);

        let token = folder.path().join("token");
        fs::write(&token, "x").unwrap();
        fs::set_permissions(&token, fs::Permissions::from_mode(0o644)).unwrap();
        let link = folder.path().join("token-link");
        std::os::unix::fs::symlink(&token, &link).unwrap();
        assert_eq!(inspect(&link, false), Some(Problem::Link));
        assert!(tighten(&link, false).is_err());
        assert_eq!(fs::metadata(&token).unwrap().mode() & 0o777, 0o644);
        tighten(&token, false).unwrap();
        assert_eq!(fs::metadata(&token).unwrap().mode() & 0o777, 0o600);
        assert_eq!(inspect(&folder.path().join("missing"), false), None);

        let linked_folder = folder.path().join("linked-folder");
        std::os::unix::fs::symlink(&state, &linked_folder).unwrap();
        assert!(
            private_folder(&linked_folder)
                .unwrap_err()
                .contains("is a link")
        );
        private_folder(&folder.path().join("a/b")).unwrap();
        assert_eq!(
            fs::metadata(folder.path().join("a/b")).unwrap().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn paths_become_absolute_and_short() {
        let home = Path::new("/Users/someone");
        assert_eq!(
            absolute("~/hub", home, Path::new("/tmp")),
            Path::new("/Users/someone/hub")
        );
        assert_eq!(
            absolute("hub", home, Path::new("/work")),
            Path::new("/work/hub")
        );
        assert_eq!(
            absolute("/abs", home, Path::new("/work")),
            Path::new("/abs")
        );
        assert_eq!(
            shown(Path::new("/Users/someone/Library/x.log"), home),
            "~/Library/x.log"
        );
        assert_eq!(shown(Path::new("/var/log"), home), "/var/log");
    }
}
