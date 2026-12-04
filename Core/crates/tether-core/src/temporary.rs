//! Temporary simulators: made by one agent connection for its own session and deleted when that
//! connection closes.
//!
//! This only keeps who made which simulator. The simulators themselves are made and deleted by
//! the registry, and the app keeps its own record of their ids on disk so that a Tether that
//! crashed deletes them at its next launch (see `TemporarySimulatorRecord` in the app's
//! TetherCore package). A simulator is deleted here only when this connection made it as
//! temporary, and only by its id, never by name.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::device::DeviceRegistry;
use crate::model::{DeviceKind, DeviceState};

/// Who made a temporary simulator: one agent connection.
pub type Owner = u64;

#[derive(Default)]
pub struct TemporarySimulators {
    next_owner: AtomicU64,
    /// Every temporary simulator that exists now, with the connection that made it.
    made: Mutex<Vec<(String, Owner)>>,
}

impl TemporarySimulators {
    /// A new connection's identity. Never zero.
    pub fn new_owner(&self) -> Owner {
        self.next_owner.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn made(&self) -> std::sync::MutexGuard<'_, Vec<(String, Owner)>> {
        self.made.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Records that `owner` made the simulator `id` as temporary.
    pub fn track(&self, owner: Owner, id: &str) {
        let mut made = self.made();
        if !made.iter().any(|(known, _)| known == id) {
            made.push((id.to_owned(), owner));
        }
    }

    /// Whether `owner` made `id` as temporary: the one case where deleting asks no one.
    pub fn is_owned_by(&self, owner: Owner, id: &str) -> bool {
        self.made()
            .iter()
            .any(|(known, by)| known == id && *by == owner)
    }

    /// Whether any connection made `id` as temporary.
    pub fn is_temporary(&self, id: &str) -> bool {
        self.made().iter().any(|(known, _)| known == id)
    }

    /// The simulator is gone (deleted by whoever), so nothing is left to delete for it.
    pub fn forget(&self, id: &str) {
        self.made().retain(|(known, _)| known != id);
    }

    /// The ids `owner` made and has not deleted yet.
    pub fn ids_of(&self, owner: Owner) -> Vec<String> {
        self.made()
            .iter()
            .filter(|(_, by)| *by == owner)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Deletes every temporary simulator `owner` made, by id, and returns the ids deleted. A
    /// simulator that is already gone is forgotten; one that fails to delete is forgotten too
    /// (the app's record of it stays on disk, so the next launch tries again).
    pub async fn delete_owned_by(&self, registry: &DeviceRegistry, owner: Owner) -> Vec<String> {
        let mut deleted = Vec::new();
        for id in self.ids_of(owner) {
            if delete(registry, &id).await {
                deleted.push(id.clone());
            }
            self.forget(&id);
        }
        deleted
    }

    /// Deletes every temporary simulator any connection made.
    pub async fn delete_all(&self, registry: &DeviceRegistry) -> Vec<String> {
        let owners: Vec<Owner> = {
            let made = self.made();
            let mut owners: Vec<Owner> = made.iter().map(|(_, by)| *by).collect();
            owners.sort_unstable();
            owners.dedup();
            owners
        };
        let mut deleted = Vec::new();
        for owner in owners {
            deleted.extend(self.delete_owned_by(registry, owner).await);
        }
        deleted
    }
}

/// Deletes the simulator `id`, shutting it down first. False when there is no such simulator or
/// it could not be deleted. Anything that is not a simulator is left alone.
async fn delete(registry: &DeviceRegistry, id: &str) -> bool {
    let Some(device) = registry
        .devices(true)
        .await
        .into_iter()
        .find(|device| device.id == id)
    else {
        return false;
    };
    if device.kind != DeviceKind::Simulator {
        return false;
    }
    if matches!(device.state, DeviceState::Booted | DeviceState::Booting)
        && registry.shutdown(id).await.is_err()
    {
        return false;
    }
    registry.delete_device(id).await.is_ok()
}
