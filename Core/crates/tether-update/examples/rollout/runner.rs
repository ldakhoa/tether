//! The boundary to the updater. This example never launches the installer. The integration
//! test uses these same requests and receipts with the update runner's fake package manager.

use sha2::{Digest, Sha256};
use tether_update::{Outcome, Progress, Request, Stage, Version, schedule::Batch};

/// One id per installation, decision and exact release. Never request an immediate restart.
pub fn request(batch: &Batch, machine: &str, from: Version) -> Option<Request> {
    if !batch
        .machines
        .iter()
        .any(|(id, v)| id == machine && *v == from)
    {
        return None;
    }
    let key = serde_json::to_vec(&(batch.started_at, &batch.release, machine, from)).ok()?;
    Some(Request {
        id: format!("{:x}", Sha256::digest(key)),
        version: batch.release.version,
        now: false,
    })
}

/// The service manager's success is necessary. The caller still has to check the running
/// build, the connection, a fresh device operation and its release.
pub fn returned(request: &Request, from: Version, progress: &Progress) -> bool {
    progress.id == request.id
        && progress.by_hub
        && !request.now
        && progress.from == from
        && progress.to == Some(request.version)
        && progress.stage == Stage::Restarting
        && progress.outcome == Some(Outcome::Updated)
        && progress.reason.is_none()
        && progress.failed_at.is_none()
        && progress
            .finished_at
            .is_some_and(|end| end >= progress.started_at)
        && !progress.down
}
