//! Folders travel as tar streams. This unpacks one without letting it reach outside its folder.
//!
//! Every member is created relative to an open handle on its parent folder, and every folder on
//! the way is opened without following links, so no member can pass through a link, whatever
//! the archive did before it. Only plain files, folders and relative links that stay inside are
//! taken: an absolute path, `..`, a hard link, a device or pipe, or a second member of the same
//! name refuses the whole archive. Files keep only whether they are executable; owners, times
//! and other bits are dropped.
//!
//! A link may climb with `..` only at the start of its target. Climbing later, after a name that
//! could itself be a link, would move relative to wherever that link points and not to where the
//! name looks to be, so `a/b/up/..` with `up -> ../..` would leave the folder.
//!
//! Everything the tar reader takes in before a member's data (its header, a long name, pax
//! records, a sparse table) counts against [`MAX_HEADER`], so a member cannot make it hold a
//! large name or table in memory.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Component, Path};
use std::rc::Rc;

use rustix::fs::{Mode, OFlags};

use super::MAX_MEMBERS;

/// The deepest member path, in folders.
pub const MAX_DEPTH: usize = 64;
/// The longest member path, in bytes.
pub const MAX_PATH: usize = 1024;
/// The most bytes the tar reader may take in to find the next member: headers, long names, pax
/// records and sparse tables together. A file's own data does not count.
pub const MAX_HEADER: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("the archive holds a member Tether does not unpack")]
    Forbidden,
    #[error("the archive holds too many members")]
    TooManyMembers,
    #[error("the archive's files are larger than allowed")]
    TooLarge,
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl ArchiveError {
    pub fn code(&self) -> super::Code {
        match self {
            Self::Forbidden => super::Code::BadArchive,
            Self::TooManyMembers => super::Code::TooManyMembers,
            Self::TooLarge => super::Code::TooLarge,
            Self::Io(_) => super::Code::BadArchive,
        }
    }
}

/// What an unpacked archive held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unpacked {
    pub members: usize,
    /// The bytes of all its files.
    pub bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// A folder; `false` while only created as some member's parent.
    Folder(bool),
    File,
    Link,
}

/// Unpack the tar stream `source` into the new folder `destination`, which must not exist yet.
/// Its files may hold at most `limit` bytes together.
pub fn unpack(source: impl Read, destination: &Path, limit: u64) -> Result<Unpacked, ArchiveError> {
    rustix::fs::mkdir(destination, Mode::from_raw_mode(0o700)).map_err(io::Error::from)?;
    let root = open_folder(&rustix::fs::CWD, destination).map_err(io::Error::from)?;
    let budget = Budget::default();
    let mut archive = tar::Archive::new(Budgeted {
        inner: source,
        budget: budget.clone(),
    });
    let mut seen: HashMap<Vec<OsString>, Seen> = HashMap::new();
    let mut parent: Option<(Vec<OsString>, OwnedFd)> = None;
    let mut unpacked = Unpacked {
        members: 0,
        bytes: 0,
    };
    let mut entries = archive.entries()?;
    loop {
        budget.limit(MAX_HEADER);
        let Some(entry) = entries.next() else { break };
        let mut entry = entry.map_err(over_budget)?;
        let kind = entry.header().entry_type();
        if matches!(
            kind,
            tar::EntryType::XGlobalHeader | tar::EntryType::XHeader
        ) {
            continue;
        }
        let path = entry.path()?.into_owned();
        if path.as_os_str().len() > MAX_PATH {
            return Err(ArchiveError::Forbidden);
        }
        let mut parts = Vec::new();
        for component in path.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_owned()),
                Component::CurDir => {}
                _ => return Err(ArchiveError::Forbidden),
            }
        }
        if parts.is_empty() {
            // `./`, the folder itself.
            if kind.is_dir() {
                continue;
            }
            return Err(ArchiveError::Forbidden);
        }
        if parts.len() > MAX_DEPTH {
            return Err(ArchiveError::Forbidden);
        }
        unpacked.members += 1;
        if unpacked.members > MAX_MEMBERS {
            return Err(ArchiveError::TooManyMembers);
        }
        let name = parts.pop().expect("one part at least");
        // Every folder on the way: it must be a folder this archive made, never a file or link.
        for depth in 1..=parts.len() {
            match seen.get(&parts[..depth]) {
                Some(Seen::Folder(_)) => {}
                Some(_) => return Err(ArchiveError::Forbidden),
                None => {
                    let above = walk(&root, &parts[..depth - 1])?;
                    rustix::fs::mkdirat(&above, &parts[depth - 1], Mode::from_raw_mode(0o700))
                        .map_err(refused)?;
                    seen.insert(parts[..depth].to_vec(), Seen::Folder(false));
                    unpacked.members += 1;
                    if unpacked.members > MAX_MEMBERS {
                        return Err(ArchiveError::TooManyMembers);
                    }
                }
            }
        }
        if parent.as_ref().is_none_or(|(path, _)| *path != parts) {
            parent = Some((parts.clone(), walk(&root, &parts)?));
        }
        let folder = &parent.as_ref().expect("opened above").1;
        let mut key = parts;
        key.push(name.clone());
        let previous = seen.get(&key).copied();
        match kind {
            tar::EntryType::Directory => {
                match previous {
                    // Created earlier as a parent: this member only names it.
                    Some(Seen::Folder(false)) => unpacked.members -= 1,
                    Some(_) => return Err(ArchiveError::Forbidden),
                    None => rustix::fs::mkdirat(folder, &name, Mode::from_raw_mode(0o700))
                        .map_err(refused)?,
                }
                seen.insert(key, Seen::Folder(true));
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => {
                if previous.is_some() {
                    return Err(ArchiveError::Forbidden);
                }
                let size = entry.header().entry_size()?;
                unpacked.bytes = unpacked.bytes.saturating_add(size);
                if unpacked.bytes > limit {
                    return Err(ArchiveError::TooLarge);
                }
                let executable = entry.header().mode().is_ok_and(|mode| mode & 0o111 != 0);
                let file = rustix::fs::openat(
                    folder,
                    &name,
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::from_raw_mode(if executable { 0o700 } else { 0o600 }),
                )
                .map_err(refused)?;
                let mut file = File::from(file);
                budget.lift();
                let copied = io::copy(&mut (&mut entry).take(size), &mut file)?;
                if copied != size {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                }
                seen.insert(key, Seen::File);
            }
            tar::EntryType::Symlink => {
                if previous.is_some() {
                    return Err(ArchiveError::Forbidden);
                }
                let target = entry
                    .link_name()?
                    .ok_or(ArchiveError::Forbidden)?
                    .into_owned();
                if !stays_inside(&target, key.len() - 1) {
                    return Err(ArchiveError::Forbidden);
                }
                rustix::fs::symlinkat(&target, folder, &name).map_err(refused)?;
                seen.insert(key, Seen::Link);
            }
            _ => return Err(ArchiveError::Forbidden),
        }
    }
    Ok(unpacked)
}

/// Whether a link at `depth` folders below the root, pointing at `target`, stays inside it.
///
/// The link's own folder is a real folder (members are never created through links), so the
/// `..` at the start of the target climb real folders. After the first name, `..` is refused:
/// that name may be a link, and `..` would then climb from wherever it points.
fn stays_inside(target: &Path, depth: usize) -> bool {
    if target.as_os_str().is_empty() || target.as_os_str().len() > MAX_PATH {
        return false;
    }
    let mut climbing = true;
    let mut up = 0usize;
    for component in target.components() {
        match component {
            Component::Normal(_) => climbing = false,
            Component::CurDir => {}
            Component::ParentDir if climbing => {
                up += 1;
                if up > depth {
                    return false;
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    true
}

/// How many more bytes the tar reader may take in; `None` while it copies a file's data.
#[derive(Clone, Default)]
struct Budget(Rc<Cell<Option<u64>>>);

impl Budget {
    fn limit(&self, bytes: u64) {
        self.0.set(Some(bytes));
    }

    fn lift(&self) {
        self.0.set(None);
    }
}

/// The error a reader returns once a member's header passes [`MAX_HEADER`].
#[derive(Debug, thiserror::Error)]
#[error("a member's header is larger than allowed")]
struct HeaderTooLarge;

struct Budgeted<R> {
    inner: R,
    budget: Budget,
}

impl<R: Read> Read for Budgeted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(left) = self.budget.0.get() else {
            return self.inner.read(buffer);
        };
        if left == 0 {
            return Err(io::Error::other(HeaderTooLarge));
        }
        let wanted = buffer
            .len()
            .min(usize::try_from(left).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buffer[..wanted])?;
        self.budget.0.set(Some(left - read as u64));
        Ok(read)
    }
}

/// A header past its budget refuses the archive; any other error stays what it was.
fn over_budget(error: io::Error) -> ArchiveError {
    let too_large = error
        .get_ref()
        .is_some_and(|inner| inner.is::<HeaderTooLarge>());
    if too_large {
        ArchiveError::Forbidden
    } else {
        ArchiveError::Io(error)
    }
}

fn open_folder(
    at: &impl std::os::fd::AsFd,
    name: impl rustix::path::Arg,
) -> rustix::io::Result<OwnedFd> {
    rustix::fs::openat(
        at,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
}

/// Open the folder at `parts` below `root`, never following a link.
fn walk(root: &OwnedFd, parts: &[OsString]) -> Result<OwnedFd, ArchiveError> {
    let mut folder = open_folder(root, ".").map_err(refused)?;
    for part in parts {
        folder = open_folder(&folder, part.as_os_str()).map_err(refused)?;
    }
    Ok(folder)
}

/// A file system refusal caused by the archive's own members is the archive's fault.
fn refused(error: rustix::io::Errno) -> ArchiveError {
    use rustix::io::Errno;
    match error {
        Errno::EXIST | Errno::LOOP | Errno::NOTDIR | Errno::ISDIR | Errno::NAMETOOLONG => {
            ArchiveError::Forbidden
        }
        error => ArchiveError::Io(error.into()),
    }
}

/// Write folder `folder` as a tar stream: its files, folders and links, without owners or times.
pub fn pack(folder: &Path, sink: impl Write) -> io::Result<()> {
    let mut builder = tar::Builder::new(sink);
    builder.mode(tar::HeaderMode::Deterministic);
    builder.follow_symlinks(false);
    builder.append_dir_all(".", folder)?;
    builder.into_inner()?.flush()
}
