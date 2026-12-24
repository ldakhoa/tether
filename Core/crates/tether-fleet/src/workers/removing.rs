//! The supervisor's half of removing a version of the pool when an administrator of the hub asks.
//!
//! A worker leaves the request in the pool (see [`tether_hub_link::baseline::removal`]). It is
//! carried out here, beside the loop, with the checks of `tether-fleet baseline remove`: a version
//! stays while a device, a preparation, a supervisor or a workers file uses it. Requests are taken
//! only while the workers file says `remote_remove`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use tether_hub_link::baseline::removal::{self, Answer};

use super::config::WorkersFile;
use crate::baseline::manage::{Stays, remove_unused};

/// The removals of one supervisor.
#[derive(Default)]
pub struct Removing {
    job: Option<JoinHandle<()>>,
    /// Whether the job goes on to the next request: false once the owner took the permission back.
    allowed: Arc<AtomicBool>,
    /// The folder could not be made; said once.
    refused: bool,
}

impl Removing {
    /// One pass. The answer is a sentence when requests cannot be taken although the file allows
    /// them.
    pub fn pass(&mut self, file: &WorkersFile) -> Option<&'static str> {
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.job = None;
        }
        self.allowed.store(file.remote_remove, Ordering::Relaxed);
        if !file.remote_remove {
            self.refused = false;
            // A removal under way still remembers there who asked for it.
            if self.job.is_none() {
                removal::close(&file.pool);
            }
            return None;
        }
        if let Err(sentence) = removal::open(&file.pool) {
            return (!std::mem::replace(&mut self.refused, true)).then_some(sentence);
        }
        self.refused = false;
        if self.job.is_none() && removal::waiting(&file.pool) {
            let pool = file.pool.clone();
            let allowed = self.allowed.clone();
            self.job = Some(std::thread::spawn(move || work(&pool, &allowed)));
        }
        None
    }

    /// Waits for a removal under way, so that the end of the supervisor does not cut it off.
    pub fn finish(&mut self) {
        self.allowed.store(false, Ordering::Relaxed);
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

/// Carries out what waits, one after the other.
fn work(pool: &Path, allowed: &AtomicBool) {
    while allowed.load(Ordering::Relaxed) {
        let Some(order) = removal::take(pool) else {
            return;
        };
        // Before the version goes: afterwards nobody could say who asked for it.
        let answer = if removal::remember(pool, &order) {
            carry_out(pool, &order.baseline)
        } else {
            Answer::Failed
        };
        if answer != Answer::Removed {
            removal::forget(pool, &order);
        }
        removal::answer(pool, &order, answer);
    }
}

fn carry_out(pool: &Path, baseline: &str) -> Answer {
    match remove_unused(pool, baseline, None, true) {
        Ok(_) => Answer::Removed,
        Err(Stays::Missing) => Answer::NoSuchVersion,
        Err(Stays::InUse(_)) => Answer::InUse,
        Err(Stays::Other(_)) => Answer::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;
    use tether_fleet_client::worker::{Baseline, Platform, hold};

    use crate::workers::named;

    const SIMULATOR: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-27-0";

    /// A pool with `shop@1` and `phone@1`, of which the workers file names the second.
    fn pool() -> (tempfile::TempDir, WorkersFile) {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        for dir in ["", "pool", "pool/1"].map(|folder| base.join(folder)) {
            let _ = std::fs::create_dir(&dir);
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let value = json!({"version":1,"hub":"https://hub.example.com",
            "pool": base.join("pool"), "state": base.join("state"), "tokens": base.join("tokens"),
            "remote_remove": true, "targets":[{"baseline":"phone@1","ready":1}]});
        let path = base.join("workers.json");
        std::fs::write(&path, value.to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let file = WorkersFile::load(&path).unwrap();
        for id in ["shop@1", "phone@1"] {
            Baseline::create(&file.pool, id, Platform::Ios, SIMULATOR).unwrap();
        }
        named::note(&path, &file).unwrap();
        (root, file)
    }

    /// Asks as a worker does, while the supervisor makes its passes.
    async fn ask(removing: &mut Removing, file: &WorkersFile, baseline: &str) -> Answer {
        let (pool, id) = (file.pool.clone(), baseline.to_owned());
        let asked = tokio::spawn(async move { removal::ask(&pool, id, "r1".into()).await });
        while !asked.is_finished() {
            assert_eq!(removing.pass(file), None);
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        asked.await.unwrap()
    }

    #[tokio::test]
    async fn a_version_goes_only_when_nothing_here_uses_it() {
        let (_root, file) = pool();
        let mut removing = Removing::default();
        removing.pass(&file);
        assert!(removal::accepts(&file.pool));
        assert_eq!(
            ask(&mut removing, &file, "phone@1").await,
            Answer::InUse,
            "the workers file names it"
        );
        let held = hold(&file.pool, "shop@1").unwrap();
        assert_eq!(ask(&mut removing, &file, "shop@1").await, Answer::InUse);
        assert!(Baseline::load(&file.pool, "shop@1").is_ok());
        drop(held);
        assert_eq!(ask(&mut removing, &file, "shop@1").await, Answer::Removed);
        assert!(Baseline::load(&file.pool, "shop@1").is_err());
        assert_eq!(
            ask(&mut removing, &file, "shop@1").await,
            Answer::NoSuchVersion
        );
        removing.finish();
    }

    #[tokio::test]
    async fn a_pool_that_does_not_allow_it_takes_no_request_and_drops_those_that_wait() {
        let (_root, mut file) = pool();
        let mut removing = Removing::default();
        removing.pass(&file);
        // Left while the supervisor was busy, and the owner changed the file meanwhile.
        let pool = file.pool.clone();
        let asked =
            tokio::spawn(async move { removal::ask(&pool, "shop@1".into(), "r1".into()).await });
        while !removal::waiting(&file.pool) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        file.remote_remove = false;
        removing.pass(&file);
        assert_eq!(asked.await.unwrap(), Answer::NotAllowed);
        assert!(!removal::accepts(&file.pool));
        let said = removal::ask(&file.pool, "shop@1".into(), "r2".into()).await;
        assert_eq!(said, Answer::NotAllowed);
        assert!(Baseline::load(&file.pool, "shop@1").is_ok());
        assert_eq!(
            std::fs::read_dir(&file.pool)
                .unwrap()
                .filter(|entry| { entry.as_ref().unwrap().file_name() == removal::FOLDER })
                .count(),
            0
        );
    }
}
