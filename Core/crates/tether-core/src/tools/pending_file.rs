//! A file that takes its name only once it is complete.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use uuid::Uuid;

use super::exec::numbered_names;

const PREFIX: &str = ".tether-";
const SUFFIX: &str = ".partial";
/// A file that is being written changes every moment.
const ABANDONED: Duration = Duration::from_secs(60 * 60);

/// Removes the unfinished files in `folder` of hosts that were killed while they wrote them. They
/// hold what the person asked to export, credentials included, under a name that nobody sees.
fn remove_abandoned(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let id = name
            .to_str()
            .and_then(|name| name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX));
        let ours = id.is_some_and(|id| Uuid::parse_str(id).is_ok());
        let untouched = || {
            let file = entry.metadata().ok().filter(|m| m.is_file())?;
            file.modified().ok()?.elapsed().ok()
        };
        if ours && untouched().is_some_and(|age| age > ABANDONED) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A file being written beside its destination. Until [`finish`](Self::finish) moves it there,
/// what the destination held stays as it was; dropped before that, the file is removed.
pub(super) struct PendingFile {
    path: PathBuf,
    /// The file to replace, when the destination is a link to it.
    replaces: Option<PathBuf>,
    /// False when the file is written in place, or has been moved.
    temporary: bool,
}

impl PendingFile {
    /// Starts a file in `folder`, or in place of `destination` when that is given. A file that is
    /// there passes on its permissions, and is refused when it could not be written to.
    pub fn new(folder: &Path, destination: Option<&Path>) -> io::Result<Self> {
        let Some(destination) = destination else {
            return Self::beside(folder, None);
        };
        match fs::symlink_metadata(destination) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Self::beside(folder, None),
            Err(e) => return Err(e),
            Ok(_) => {}
        }
        let in_place = Self {
            path: destination.to_path_buf(),
            replaces: None,
            temporary: false,
        };
        let existing = match fs::metadata(destination) {
            Ok(existing) if existing.is_file() => existing,
            // A pipe, or a link to a file that does not exist yet: only writing to it will do.
            _ => return Ok(in_place),
        };
        OpenOptions::new().write(true).open(destination)?;
        let replaces = fs::canonicalize(destination)?;
        let folder = replaces.parent().unwrap_or(folder);
        match Self::beside(folder, Some(existing.permissions())) {
            Ok(mut file) => {
                file.replaces = Some(replaces);
                Ok(file)
            }
            // The file may be written to, but its folder takes no new one.
            Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(in_place),
            Err(e) => Err(e),
        }
    }

    fn beside(folder: &Path, permissions: Option<Permissions>) -> io::Result<Self> {
        remove_abandoned(folder);
        let path = folder.join(format!("{PREFIX}{}{SUFFIX}", Uuid::new_v4()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        if let Some(permissions) = permissions {
            // Some file systems have none to set.
            let _ = file.set_permissions(permissions);
        }
        Ok(Self {
            path,
            replaces: None,
            temporary: true,
        })
    }

    /// Where to write.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Gives the complete file its name, replacing a file that has it.
    pub fn finish(mut self, destination: &Path) -> io::Result<()> {
        if self.temporary {
            fs::rename(&self.path, self.replaces.as_deref().unwrap_or(destination))?;
            self.temporary = false;
        }
        Ok(())
    }

    /// Gives the complete file `name` in `folder`, or a numbered one when that is taken, and
    /// returns where it is. Files that finish at the same time each get their own name.
    pub fn finish_unused(self, folder: &Path, name: &str) -> io::Result<PathBuf> {
        for destination in numbered_names(folder, name) {
            // Whoever creates the file has the name.
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
            {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
                Ok(_) => {}
            }
            if let Err(e) = self.finish(&destination) {
                let _ = fs::remove_file(&destination);
                return Err(e);
            }
            return Ok(destination);
        }
        Err(ErrorKind::AlreadyExists.into())
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if self.temporary {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The folders made for a file. Dropped before [`keep`](Self::keep), those still empty are
/// removed.
pub(super) struct NewFolders(Vec<PathBuf>);

impl NewFolders {
    /// Creates `folder` and the folders above it that are missing.
    pub fn create(folder: &Path) -> io::Result<Self> {
        let missing = folder
            .ancestors()
            .take_while(|f| !f.as_os_str().is_empty() && !f.exists())
            .map(Path::to_path_buf)
            .collect();
        let new = Self(missing);
        fs::create_dir_all(folder)?;
        Ok(new)
    }

    pub fn keep(mut self) {
        self.0.clear();
    }
}

impl Drop for NewFolders {
    fn drop(&mut self) {
        // The innermost comes first.
        for folder in &self.0 {
            let _ = fs::remove_dir(folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn write(folder: &Path, destination: &Path, text: &str) -> io::Result<()> {
        let file = PendingFile::new(folder, Some(destination))?;
        fs::write(file.path(), text)?;
        file.finish(destination)
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_old_file_stays_until_the_new_one_is_complete() {
        let folder = tempfile::tempdir().unwrap();
        let to = folder.path().join("a.har");
        write(folder.path(), &to, "old").unwrap();
        let file = PendingFile::new(folder.path(), Some(&to)).unwrap();
        fs::write(file.path(), "ne").unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "old");
        drop(file);
        assert_eq!(fs::read_to_string(&to).unwrap(), "old");
        assert_eq!(names(folder.path()), ["a.har"]);
        write(folder.path(), &to, "new").unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(names(folder.path()), ["a.har"]);
    }

    #[test]
    fn files_that_finish_together_each_get_a_name() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        symlink(folder.join("nothing"), folder.join("a.har")).unwrap();
        let mut taken = std::collections::BTreeSet::new();
        for _ in 0..20 {
            let start = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                let threads: Vec<_> = (0..8)
                    .map(|n| {
                        let start = &start;
                        scope.spawn(move || {
                            let file = PendingFile::new(folder, None).unwrap();
                            fs::write(file.path(), n.to_string()).unwrap();
                            start.wait();
                            let path = file.finish_unused(folder, "a.har").unwrap();
                            assert_eq!(fs::read_to_string(&path).unwrap(), n.to_string());
                            path
                        })
                    })
                    .collect();
                for thread in threads {
                    assert!(taken.insert(thread.join().unwrap()), "a name given twice");
                }
            });
        }
        // The link keeps its name.
        assert_eq!(names(folder).len(), 161);
        assert!(!folder.join("a.har").exists());
    }

    #[test]
    fn what_a_killed_host_left_is_removed_by_the_next_export() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let partial = |n: u128| format!(".tether-{}.partial", Uuid::from_u128(n));
        let long_ago = std::time::SystemTime::now() - 2 * ABANDONED;
        let place = |name: &str, old: bool| {
            let file = fs::File::create(folder.join(name)).unwrap();
            if old {
                file.set_modified(long_ago).unwrap();
            }
        };
        place(&partial(1), true);
        // Another host may be writing this one, and these are not ours.
        place(&partial(2), false);
        place(".tether-notes.partial", true);
        place("old.har", true);
        symlink(folder.join("old.har"), folder.join(partial(3))).unwrap();

        write(folder, &folder.join("a.har"), "new").unwrap();
        let mut left = vec![
            partial(2),
            partial(3),
            ".tether-notes.partial".into(),
            "a.har".into(),
            "old.har".into(),
        ];
        left.sort();
        assert_eq!(names(folder), left);
    }

    #[test]
    fn only_new_and_empty_folders_are_removed() {
        let folder = tempfile::tempdir().unwrap();
        let there = folder.path().join("there");
        fs::create_dir(&there).unwrap();
        drop(NewFolders::create(&there.join("a/b")).unwrap());
        assert!(names(&there).is_empty());
        let new = NewFolders::create(&there.join("a/b")).unwrap();
        fs::write(there.join("a/mine"), "").unwrap();
        drop(new);
        assert_eq!(names(&there.join("a")), ["mine"]);
        NewFolders::create(&there.join("c")).unwrap().keep();
        assert_eq!(names(&there), ["a", "c"]);
    }

    #[test]
    fn permissions_and_links_stay() {
        let folder = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let real = elsewhere.path().join("real.har");
        let link = folder.path().join("link.har");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, Permissions::from_mode(0o600)).unwrap();
        symlink(&real, &link).unwrap();
        write(folder.path(), &link, "new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(names(elsewhere.path()), ["real.har"]);

        // A link to nothing yet makes the file it names.
        let later = elsewhere.path().join("later.har");
        let link = folder.path().join("later.har");
        symlink(&later, &link).unwrap();
        write(folder.path(), &link, "new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&later).unwrap(), "new");
    }

    #[test]
    fn a_read_only_file_is_refused_and_a_read_only_folder_is_not_in_the_way() {
        let folder = tempfile::tempdir().unwrap();
        let to = folder.path().join("a.har");
        fs::write(&to, "old").unwrap();
        fs::set_permissions(&to, Permissions::from_mode(0o444)).unwrap();
        if OpenOptions::new().write(true).open(&to).is_ok() {
            return; // Run by the superuser, whom permissions do not stop.
        }
        let refused = write(folder.path(), &to, "new").unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&to).unwrap(), "old");

        fs::set_permissions(&to, Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(folder.path(), Permissions::from_mode(0o555)).unwrap();
        let written = write(folder.path(), &to, "new");
        let other = write(folder.path(), &folder.path().join("b.har"), "new");
        fs::set_permissions(folder.path(), Permissions::from_mode(0o755)).unwrap();
        written.unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(other.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(names(folder.path()), ["a.har"]);
    }
}
