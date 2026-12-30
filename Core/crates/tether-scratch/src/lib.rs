//! What the tests of several crates share: temporary folders, and [`obey_permissions`] for tests
//! that take a permission away.
//!
//! Everything a test program makes here sits in one folder of its
//! own, which is removed when the program ends, whether its tests passed or not. Only a program
//! that is killed leaves its folder behind.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

mod permissions;

pub use permissions::{ObeyPermissions, obey_permissions};

static IN_TEMP_DIR: OnceLock<PathBuf> = OnceLock::new();
static IN_TMP: OnceLock<PathBuf> = OnceLock::new();

/// A new empty folder, in the system's temporary directory.
pub fn folder(name: &str) -> PathBuf {
    let folder = path(name);
    std::fs::create_dir(&folder).unwrap();
    folder
}

/// A path like [`folder`]'s where nothing exists yet.
pub fn path(name: &str) -> PathBuf {
    numbered(root(&IN_TEMP_DIR, &std::env::temp_dir()), name)
}

/// A path for a socket, in a folder that does not exist yet. It is under `/tmp` because
/// `$TMPDIR` can be too long for a socket.
pub fn socket_path(name: &str) -> PathBuf {
    numbered(root(&IN_TMP, Path::new("/tmp")), name).join("mcp.sock")
}

fn numbered(root: &Path, name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    root.join(format!("{name}-{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}

fn root(root: &'static OnceLock<PathBuf>, parent: &Path) -> &'static Path {
    root.get_or_init(|| {
        let folder = tempfile::Builder::new()
            .prefix("tether-test-")
            .tempdir_in(parent)
            .unwrap()
            .keep();
        static AT_EXIT: OnceLock<()> = OnceLock::new();
        AT_EXIT.get_or_init(|| {
            // SAFETY: `remove_roots` is a plain function that never unwinds.
            assert_eq!(unsafe { libc::atexit(remove_roots) }, 0);
        });
        folder
    })
}

extern "C" fn remove_roots() {
    for root in [&IN_TEMP_DIR, &IN_TMP]
        .into_iter()
        .filter_map(OnceLock::get)
    {
        // A server that a test left running may still be writing, so try more than once.
        for _ in 0..5 {
            if std::fs::remove_dir_all(root).is_ok() || !root.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "TETHER_SCRATCH_TEST_LIST";

    /// Runs this test again in a program of its own, which reports its folders and then fails.
    #[test]
    fn a_program_that_ends_leaves_nothing_behind() {
        if let Some(list) = std::env::var_os(LIST) {
            let (made, missing, socket) = (folder("made"), path("missing"), socket_path("socket"));
            assert!(made.is_dir() && !missing.exists() && !socket.parent().unwrap().exists());
            std::fs::write(made.join("file"), "text").unwrap();
            std::fs::create_dir(socket.parent().unwrap()).unwrap();
            let roots = [made.parent().unwrap(), socket.ancestors().nth(2).unwrap()];
            std::fs::write(list, roots.map(|r| r.to_str().unwrap()).join("\n")).unwrap();
            panic!("a failing test must not keep its folders either");
        }
        let list = folder("list").join("roots");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("a_program_that_ends_leaves_nothing_behind")
            .env(LIST, &list)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success());
        let roots = std::fs::read_to_string(list).unwrap();
        assert_eq!(roots.lines().count(), 2);
        for root in roots.lines() {
            assert!(!Path::new(root).exists(), "{root} was left behind");
        }
    }
}
