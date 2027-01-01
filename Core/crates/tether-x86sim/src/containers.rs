//! An app's files and preferences. Its containers are folders on this machine, and the app
//! decides what is in them, links included: nothing here follows a link, so none can lead out of
//! the container.
use std::ffi::{CStr, CString};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{Read, copy};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tether_core::app_files::{AppContainer, AppFileEntry, FileKind};
use tether_core::model::{DeviceError, DeviceResult};
use tether_core::user_defaults::{DefaultsDomain, DomainContents, DomainKind};

use crate::control::{Control, from_inside, json, property};
use crate::failure;
use crate::launcher::path_text;

/// How deep a folder in a container may be for a copy of the whole of it.
const MAX_DEPTH: usize = 64;

fn outside(path: &str) -> DeviceError {
    DeviceError::OperationFailed(format!(
        "{path} is a link or behind one, which Tether does not follow."
    ))
}

fn missing(path: &str) -> DeviceError {
    DeviceError::OperationFailed(format!("There is nothing at {path}."))
}

/// What keeps a thread that copies files from holding up the others.
async fn aside<T: Send + 'static>(
    work: impl FnOnce() -> DeviceResult<T> + Send + 'static,
) -> DeviceResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| failure("Reading the app's files failed."))?
}

/// Opens `name` in `folder`, and nothing that a link leads to or that lies outside it.
#[cfg(target_os = "linux")]
fn open_beneath(folder: &File, name: &CStr, flags: i32, mode: u32) -> std::io::Result<File> {
    use std::os::fd::{FromRawFd, OwnedFd};

    // SAFETY: open_how is plain numbers, for which zero is valid.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = flags as u64;
    how.mode = u64::from(mode);
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    // SAFETY: the folder is open, the name ends in NUL and `how` has the size given.
    let file = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            folder.as_raw_fd(),
            name.as_ptr(),
            &raw const how,
            size_of::<libc::open_how>(),
        )
    };
    match i32::try_from(file) {
        // SAFETY: the call above just opened it and nothing else owns it.
        Ok(file @ 0..) => Ok(unsafe { OwnedFd::from_raw_fd(file) }.into()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// No x86sim runs here. Fleet, which shares this crate, is built for the Mac too.
#[cfg(not(target_os = "linux"))]
fn open_beneath(_: &File, _: &CStr, _: i32, _: u32) -> std::io::Result<File> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Opens a file without reading it, whatever its permissions and kind.
#[cfg(target_os = "linux")]
const LOOK_ONLY: i32 = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const LOOK_ONLY: i32 = libc::O_RDONLY;

/// An open container.
struct Root(File);

impl Root {
    fn open(path: &Path) -> DeviceResult<Self> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map(Self)
            .map_err(|_| failure("The app's container cannot be opened."))
    }

    /// Opens `path`, which is relative and may be empty for the container itself, without
    /// following a link anywhere in it.
    fn at(&self, path: &str, flags: i32, mode: u32) -> DeviceResult<File> {
        let name = if path.is_empty() { "." } else { path };
        let name = CString::new(name).map_err(|_| missing(path))?;
        let error = match open_beneath(&self.0, &name, flags | libc::O_CLOEXEC, mode) {
            Ok(file) => return Ok(file),
            Err(error) => error,
        };
        Err(match error.raw_os_error() {
            Some(libc::ENOENT) => missing(path),
            Some(libc::ELOOP | libc::EXDEV) => outside(path),
            Some(libc::ENOTDIR) => {
                DeviceError::OperationFailed(format!("{path} is not in a folder."))
            }
            _ => DeviceError::OperationFailed(format!("{path} cannot be opened: {error}.")),
        })
    }

    fn folder(&self, path: &str) -> DeviceResult<File> {
        let folder = self.at(path, LOOK_ONLY | libc::O_NOFOLLOW, 0)?;
        if !folder.metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err(DeviceError::OperationFailed(format!(
                "{path} is not a folder."
            )));
        }
        self.at(path, libc::O_RDONLY | libc::O_DIRECTORY, 0)
    }

    fn list(&self, path: &str) -> DeviceResult<Vec<AppFileEntry>> {
        let unreadable = || failure("The folder cannot be read.");
        let entries = std::fs::read_dir(own(&self.folder(path)?)).map_err(|_| unreadable())?;
        entries
            .map(|entry| {
                let entry = entry.map_err(|_| unreadable())?;
                // Describes the entry itself, never what a link points to.
                let meta = entry.metadata().map_err(|_| unreadable())?;
                Ok(describe(&entry.file_name().to_string_lossy(), &meta))
            })
            .collect()
    }

    fn info(&self, path: &str) -> DeviceResult<Option<AppFileEntry>> {
        let (folder, name) = split(path);
        let found = match self.folder(folder) {
            Ok(folder) => self.entry(&folder, name),
            Err(error) => Err(error),
        };
        match found {
            Ok(meta) => Ok(Some(describe(name, &meta))),
            // Nothing there, or something above it is missing or a file.
            Err(_) if self.0.metadata().is_ok() => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn entry(&self, folder: &File, name: &str) -> DeviceResult<std::fs::Metadata> {
        let path = own(folder).join(if name.is_empty() { "." } else { name });
        path.symlink_metadata().map_err(|_| missing(name))
    }

    fn pull(&self, path: &str, to: &Path, limit: Option<u64>) -> DeviceResult<u64> {
        // Without O_NONBLOCK a pipe would wait for somebody to write to it.
        let file = self.at(path, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(DeviceError::OperationFailed(format!(
                "{path} is not a file."
            )));
        }
        let saved = || -> std::io::Result<u64> {
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder)?;
            }
            copy(
                &mut file.take(limit.unwrap_or(u64::MAX)),
                &mut File::create(to)?,
            )
        };
        saved().map_err(|error| DeviceError::OperationFailed(format!("Copying failed: {error}.")))
    }

    fn push(&self, path: &str, from: &Path) -> DeviceResult<()> {
        let (folder, name) = split(path);
        let mut source = File::open(from)
            .ok()
            .filter(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
            .ok_or_else(|| {
                DeviceError::OperationFailed(format!("{} is not a file.", from.display()))
            })?;
        let mut reached = String::new();
        for part in folder.split('/').filter(|part| !part.is_empty()) {
            let parent = self.folder(&reached)?;
            // One that is there already is fine, if it is a folder.
            let _ = DirBuilder::new()
                .mode(0o755)
                .create(own(&parent).join(part));
            if !reached.is_empty() {
                reached.push('/');
            }
            reached.push_str(part);
        }
        let parent = self.folder(folder)?;
        if let Ok(meta) = self.entry(&parent, name)
            && !meta.is_file()
        {
            return Err(if meta.is_symlink() {
                outside(path)
            } else {
                DeviceError::OperationFailed(format!("{path} is not a file."))
            });
        }
        let parent = own(&parent);
        let staged = parent.join(format!(".tether-{}", uuid::Uuid::new_v4()));
        let mut saved = || -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .open(&staged)?;
            copy(&mut source, &mut file)?;
            std::fs::rename(&staged, parent.join(name))
        };
        saved().map_err(|error| {
            let _ = std::fs::remove_file(&staged);
            DeviceError::OperationFailed(format!("Writing {path} failed: {error}."))
        })
    }

    /// Copies what is in the folder `path` into `to`, which is empty. Links and anything else
    /// that is neither a file nor a folder are left out.
    fn copy_tree(&self, path: &str, to: &Path, depth: usize) -> DeviceResult<()> {
        if depth > MAX_DEPTH {
            return Err(failure("The app's folders are nested too deeply."));
        }
        for entry in self.list(path)? {
            let inner = if path.is_empty() {
                entry.name.clone()
            } else {
                format!("{path}/{}", entry.name)
            };
            let target = to.join(&entry.name);
            match entry.kind {
                FileKind::Folder => {
                    std::fs::create_dir(&target).map_err(|_| failure("Cannot make a folder."))?;
                    self.copy_tree(&inner, &target, depth + 1)?;
                }
                FileKind::File => {
                    self.pull(&inner, &target, None)?;
                }
                FileKind::Link | FileKind::Other => {}
            }
        }
        Ok(())
    }
}

/// A path to an open folder that keeps naming it when the folder is moved or replaced.
fn own(folder: &File) -> PathBuf {
    format!("/proc/self/fd/{}", folder.as_raw_fd()).into()
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn describe(name: &str, meta: &std::fs::Metadata) -> AppFileEntry {
    let kind = if meta.is_symlink() {
        FileKind::Link
    } else if meta.is_dir() {
        FileKind::Folder
    } else if meta.is_file() {
        FileKind::File
    } else {
        FileKind::Other
    };
    AppFileEntry {
        name: name.into(),
        kind,
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: Some(meta.mtime()),
    }
}

/// The groups of `get_app_container … groups`: an id, a tab and a path in each line.
fn groups(listing: &str) -> Vec<(String, PathBuf)> {
    let mut groups: Vec<_> = listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, path)| (id.trim().to_owned(), PathBuf::from(path.trim())))
        .filter(|(id, path)| !id.is_empty() && path.is_absolute())
        .collect();
    groups.sort();
    groups
}

impl Control {
    async fn container(&self, app: &str, container: &AppContainer) -> DeviceResult<PathBuf> {
        let kind = match container {
            AppContainer::Data => "data",
            AppContainer::Group(group) if group.starts_with('-') => {
                return Err(failure("Invalid app group."));
            }
            AppContainer::Group(group) => group,
        };
        let path = self.text(&["get_app_container", app, kind], 30).await?;
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(DeviceError::OperationFailed(format!(
                "{app} has no such container."
            )));
        }
        Ok(path)
    }

    async fn root(&self, app: &str, container: &AppContainer) -> DeviceResult<Root> {
        Root::open(&self.container(app, container).await?)
    }

    pub(crate) async fn files(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Vec<AppFileEntry>> {
        let (root, path) = (self.root(app, container).await?, path.to_owned());
        aside(move || root.list(&path)).await
    }

    pub(crate) async fn file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
    ) -> DeviceResult<Option<AppFileEntry>> {
        let (root, path) = (self.root(app, container).await?, path.to_owned());
        aside(move || root.info(&path)).await
    }

    pub(crate) async fn pull(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        to: &Path,
        limit: Option<u64>,
    ) -> DeviceResult<u64> {
        let root = self.root(app, container).await?;
        let (path, to) = (path.to_owned(), to.to_owned());
        aside(move || root.pull(&path, &to, limit)).await
    }

    pub(crate) async fn push_file(
        &self,
        app: &str,
        container: &AppContainer,
        path: &str,
        from: &Path,
    ) -> DeviceResult<()> {
        let root = self.root(app, container).await?;
        let (path, from) = (path.to_owned(), from.to_owned());
        aside(move || root.push(&path, &from)).await
    }

    /// Writes the app's data as an `.xcappdata` package, as Xcode does.
    pub(crate) async fn download(&self, app: &str, folder: &Path) -> DeviceResult<PathBuf> {
        let root = self.root(app, &AppContainer::Data).await?;
        let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
        let package = folder.join(format!("{app} {stamp}.xcappdata"));
        let made = package.clone();
        let info = package_info(app);
        aside(move || {
            let data = package.join("AppData");
            std::fs::create_dir_all(folder_of(&package))
                .and_then(|()| std::fs::create_dir(&package))
                .and_then(|()| std::fs::create_dir(&data))
                .map_err(|_| failure("Cannot make the folder for the app's data."))?;
            info.to_file_xml(package.join("AppDataInfo.plist"))
                .map_err(|_| failure("Cannot write the app's data."))?;
            root.copy_tree("", &data, 0)
        })
        .await?;
        Ok(made)
    }

    /// Gives the app a data container with nothing in it, as if it had just been installed.
    pub(crate) async fn clear_app(&self, app: &str) -> DeviceResult<()> {
        let folder = self.temporary()?;
        let package = folder.path().join("empty.xcappdata");
        std::fs::create_dir_all(package.join("AppData"))
            .map_err(|_| failure("Cannot make a private folder."))?;
        package_info(app)
            .to_file_xml(package.join("AppDataInfo.plist"))
            .map_err(|_| failure("Cannot write to a private folder."))?;
        let _ = self.run(&["terminate", app], 30).await;
        self.run(&["install_app_data", path_text(&package)?], 120)
            .await
    }

    // MARK: Preferences

    /// Every domain the app saves preferences in, its own first, with the file it is in as the
    /// phone's `defaults` names it. That tool finds an app's preferences by path only.
    async fn domains(&self, app: &str) -> DeviceResult<Vec<(DefaultsDomain, String)>> {
        let file = |container: &Path, name: &str| {
            from_inside(&container.join("Library/Preferences").join(name))
        };
        let own = self.container(app, &AppContainer::Data).await?;
        let domain = |name: &str, kind| DefaultsDomain {
            name: name.into(),
            kind,
        };
        let mut domains = vec![(domain(app, DomainKind::App), file(&own, app)?)];
        // An app without groups answers with nothing or an error.
        let listing = self.text(&["get_app_container", app, "groups"], 30).await;
        for (id, path) in groups(&listing.unwrap_or_default()) {
            domains.push((domain(&id, DomainKind::AppGroup), file(&path, &id)?));
        }
        Ok(domains)
    }

    async fn domain(
        &self,
        app: &str,
        name: Option<&str>,
    ) -> DeviceResult<(DefaultsDomain, String)> {
        let mut domains = self.domains(app).await?;
        let Some(name) = name else {
            return Ok(domains.swap_remove(0));
        };
        if let Some(at) = domains.iter().position(|(domain, _)| domain.name == name) {
            return Ok(domains.swap_remove(at));
        }
        let known: Vec<_> = domains.into_iter().map(|(domain, _)| domain.name).collect();
        Err(DeviceError::OperationFailed(format!(
            "\"{name}\" is not one of this app's preference domains. It has: {}.",
            known.join(", ")
        )))
    }

    async fn saved(&self, file: &str) -> DeviceResult<Map<String, Value>> {
        let exported = match self.inside(&["defaults", "export", file, "-"], 30).await {
            Ok(exported) => exported,
            // The app has saved nothing yet.
            Err(DeviceError::OperationFailed(said))
                if said.contains("does not exist") || said.to_lowercase().contains("not found") =>
            {
                return Ok(Map::new());
            }
            Err(error) => return Err(error),
        };
        if exported.trim_ascii().is_empty() {
            return Ok(Map::new());
        }
        let list = plist::Value::from_reader(std::io::Cursor::new(exported))
            .map_err(|_| failure("The preferences are not a property list."))?;
        let Some(Value::Object(mut entries)) = json(&list) else {
            return Err(failure("The preferences are not a dictionary."));
        };
        entries.sort_keys();
        Ok(entries)
    }

    pub(crate) async fn defaults(
        &self,
        app: &str,
        name: Option<&str>,
    ) -> DeviceResult<Vec<DomainContents>> {
        let domains = match name {
            Some(_) => vec![self.domain(app, name).await?],
            None => self.domains(app).await?,
        };
        let mut contents = Vec::new();
        for (domain, file) in domains {
            let entries = self.saved(&file).await?;
            contents.push(DomainContents { domain, entries });
        }
        Ok(contents)
    }

    pub(crate) async fn set_default(
        &self,
        app: &str,
        name: Option<&str>,
        key: &str,
        value: &Value,
    ) -> DeviceResult<()> {
        let (_, file) = self.domain(app, name).await?;
        // An import merges the keys it has, which is how a value of any type goes in.
        let change =
            plist::Value::Dictionary([(key.to_owned(), property(value)?)].into_iter().collect());
        let folder = self.temporary()?;
        let staged = folder.path().join("change.plist");
        change
            .to_file_xml(&staged)
            .map_err(|_| failure("Could not save the value to write it."))?;
        self.inside(&["defaults", "import", &file, &from_inside(&staged)?], 30)
            .await
            .map(drop)
    }

    pub(crate) async fn remove_default(
        &self,
        app: &str,
        name: Option<&str>,
        key: &str,
    ) -> DeviceResult<bool> {
        let (_, file) = self.domain(app, name).await?;
        if !self.saved(&file).await?.contains_key(key) {
            return Ok(false);
        }
        self.inside(&["defaults", "delete", &file, key], 30).await?;
        Ok(true)
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

fn package_info(app: &str) -> plist::Value {
    let entry = ("CFBundleIdentifier".to_owned(), plist::Value::from(app));
    plist::Value::Dictionary([entry].into_iter().collect())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture {
        folder: tempfile::TempDir,
        root: Root,
    }

    fn fixture() -> Fixture {
        let folder = tempfile::tempdir().unwrap();
        let inside = folder.path().join("container");
        std::fs::create_dir_all(inside.join("Documents")).unwrap();
        std::fs::create_dir(folder.path().join("outside")).unwrap();
        std::fs::write(inside.join("Documents/notes.txt"), "hello").unwrap();
        std::fs::write(folder.path().join("outside/secret.txt"), "secret").unwrap();
        let root = Root::open(&inside).unwrap();
        Fixture { folder, root }
    }

    #[test]
    fn a_container_is_listed_read_and_written() {
        let Fixture { folder, root } = fixture();
        let top = root.list("").unwrap();
        assert_eq!((top.len(), top[0].kind), (1, FileKind::Folder));
        let notes = root.info("Documents/notes.txt").unwrap().unwrap();
        assert_eq!((notes.kind, notes.size), (FileKind::File, 5));
        assert_eq!(root.info("").unwrap().unwrap().kind, FileKind::Folder);
        assert_eq!(root.info("Documents/none").unwrap(), None);
        assert_eq!(root.info("Nothing/none").unwrap(), None);
        assert!(root.list("Documents/notes.txt").is_err());

        let out = folder.path().join("out/part.txt");
        assert_eq!(root.pull("Documents/notes.txt", &out, Some(3)).unwrap(), 3);
        assert_eq!(std::fs::read(&out).unwrap(), b"hel");
        assert!(root.pull("Documents", &out, None).is_err());

        root.push("tmp/deep/new.txt", &out).unwrap();
        root.push("Documents/notes.txt", &out).unwrap();
        assert!(root.push("Documents", &out).is_err());
        let inside = folder.path().join("container");
        assert_eq!(
            std::fs::read(inside.join("tmp/deep/new.txt")).unwrap(),
            b"hel"
        );
        assert_eq!(root.list("Documents").unwrap().len(), 1);

        let copied = folder.path().join("copied");
        std::fs::create_dir(&copied).unwrap();
        root.copy_tree("", &copied, 0).unwrap();
        assert_eq!(
            std::fs::read(copied.join("Documents/notes.txt")).unwrap(),
            b"hel"
        );
    }

    #[test]
    fn no_link_leads_out_of_a_container() {
        let Fixture { folder, root } = fixture();
        let inside = folder.path().join("container/Documents");
        let secret = folder.path().join("outside/secret.txt");
        symlink(&secret, inside.join("leak.txt")).unwrap();
        symlink(folder.path().join("outside"), inside.join("leak")).unwrap();
        let kind = |path: &str| root.info(path).unwrap().unwrap().kind;
        assert_eq!(kind("Documents/leak.txt"), FileKind::Link);
        assert_eq!(kind("Documents/leak"), FileKind::Link);

        let out = folder.path().join("out.txt");
        for path in [
            "Documents/leak.txt",
            "Documents/leak/secret.txt",
            "../outside/secret.txt",
        ] {
            assert!(root.pull(path, &out, None).is_err(), "{path}");
        }
        assert!(!out.exists());
        assert!(root.list("Documents/leak").is_err());
        std::fs::write(&out, "new").unwrap();
        for path in [
            "Documents/leak.txt",
            "Documents/leak/secret.txt",
            "Documents/leak/new/a",
        ] {
            assert!(root.push(path, &out).is_err(), "{path}");
        }
        assert_eq!(std::fs::read(&secret).unwrap(), b"secret");
        assert!(!folder.path().join("outside/new").exists());
    }

    #[test]
    fn groups_are_read_from_their_listing() {
        let listing = "group.b\t/v/B\nnonsense\ngroup.a\t/v/A\ngroup.c\trelative\n";
        let found = groups(listing);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0], ("group.a".into(), "/v/A".into()));
    }
}
