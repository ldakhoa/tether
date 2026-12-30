//! Which workers files use a pool. `worker setup` and `worker run` note their file in the pool,
//! so that removing a baseline can ask them even while no supervisor runs.
use std::path::{Path, PathBuf};

use tether_fleet_client::worker::changing;

use super::config::WorkersFile;
use super::store;

const FILE: &str = ".tether-workers";
const MOST: usize = 64;

fn read(pool: &Path) -> Result<Vec<PathBuf>, String> {
    let damaged = "The pool's list of workers files is damaged. Inspect .tether-workers.";
    match store::read_private(&pool.join(FILE), 64 << 10).map_err(|_| damaged)? {
        None => Ok(Vec::new()),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| damaged.into()),
    }
}

/// Notes that `file` uses its pool. Files that are gone leave the list.
pub fn note(path: &Path, file: &WorkersFile) -> Result<(), String> {
    if read(&file.pool)?.iter().any(|one| one == path) {
        return Ok(());
    }
    // Read again under the lock: another file may be noted at the same moment.
    let _lock = changing(&file.pool)?;
    let mut known = read(&file.pool)?;
    known.retain(|one| one.exists());
    if known.len() >= MOST {
        return Err(
            "More than 64 workers files use this pool. Remove the ones you do not need.".into(),
        );
    }
    known.push(path.to_owned());
    let bytes = serde_json::to_vec(&known).map_err(|_| "Cannot encode the pool's list.")?;
    store::write_private(&file.pool.join(FILE), &bytes)
}

/// A pool can have several absolute paths, for example through an alias of its parent.
fn same_pool(pool: &Path, configured: &Path) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;
    if pool == configured {
        return Ok(true);
    }
    let identity = |path: &Path| std::fs::metadata(path).map(|info| (info.dev(), info.ino()));
    let unreadable = |_| "Cannot compare the workers file's pool with this pool.".to_owned();
    let other = match identity(configured) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other.map_err(unreadable)?,
    };
    Ok(identity(pool).map_err(unreadable)? == other)
}

/// Whether a workers file of this pool names the baseline `id`. A file that no longer exists or
/// uses another pool now does not count; one that cannot be read might, so it is an error.
pub fn names(pool: &Path, id: &str) -> Result<bool, String> {
    for path in read(pool)? {
        if std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        let file = WorkersFile::load(&path).map_err(|_| {
            "A workers file of this pool cannot be read, so it may use this baseline. Run tether-fleet worker check with it."
        })?;
        if file.targets.iter().any(|target| target.uses(id)) && same_pool(pool, &file.pool)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn compare_the_pool_directories_when_a_parent_is_an_alias() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("pools");
        let pool = parent.join("one");
        std::fs::create_dir_all(&pool).unwrap();
        let alias = root.path().join("alias");
        symlink(&parent, &alias).unwrap();
        assert!(same_pool(&pool, &alias.join("one")).unwrap());
        let second = parent.join("two");
        assert!(!same_pool(&pool, &second).unwrap());
        std::fs::create_dir(&second).unwrap();
        assert!(!same_pool(&pool, &second).unwrap());
        let looped = root.path().join("loop");
        symlink(&looped, &looped).unwrap();
        assert!(same_pool(&pool, &looped).is_err());
    }

    #[test]
    fn a_pool_knows_the_workers_files_that_name_a_baseline() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let private = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        private(&base, 0o700);
        let pool = base.join("pool");
        for dir in [&pool, &pool.join("1")] {
            std::fs::create_dir(dir).unwrap();
            private(dir, 0o700);
        }
        let path = base.join("workers.json");
        let write = |baseline: &str| {
            let body = serde_json::json!({"version":1,"hub":"https://hub.example.com","pool":pool,
                "state":base.join("state"),"tokens":base.join("tokens"),
                "targets":[{"baseline":baseline,"ready":1}]});
            std::fs::write(&path, body.to_string()).unwrap();
            private(&path, 0o600);
        };
        write("shop@1#abc");
        assert!(!names(&pool, "shop@1").unwrap());
        let file = WorkersFile::load(&path).unwrap();
        note(&path, &file).unwrap();
        note(&path, &file).unwrap();
        assert_eq!(read(&pool).unwrap().len(), 1);
        // Several at once all stay in the list.
        std::thread::scope(|scope| {
            for n in 0..8 {
                let (base, path, file) = (&base, &path, &file);
                scope.spawn(move || {
                    let other = base.join(format!("other-{n}.json"));
                    std::fs::copy(path, &other).unwrap();
                    note(&other, file).unwrap();
                });
            }
        });
        assert_eq!(read(&pool).unwrap().len(), 9);
        for n in 0..8 {
            std::fs::remove_file(base.join(format!("other-{n}.json"))).unwrap();
        }
        assert!(names(&pool, "shop@1").unwrap());
        assert!(!names(&pool, "shop@2").unwrap());
        write("shop@2");
        assert!(!names(&pool, "shop@1").unwrap());
        // A file nobody can read might name it.
        std::fs::write(&path, "{").unwrap();
        assert!(names(&pool, "shop@1").is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(!names(&pool, "shop@1").unwrap());
    }
}
