//! An Android emulator's snapshots as they cross the boundary.

use tether_core::snapshot::{EmulatorSnapshot, SnapshotStatus};

/// `TetherCore.EmulatorSnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEmulatorSnapshot {
    /// The emulator's id for it, also its folder's name.
    pub id: String,
    /// The name it was saved under.
    pub name: String,
    /// When it was saved, in seconds since 1970.
    pub created_at: Option<i64>,
    /// Its size on this Mac in bytes.
    pub size_bytes: Option<u64>,
    /// `compatible`, `incompatible` or `loaded`.
    pub status: String,
}

impl From<FfiEmulatorSnapshot> for EmulatorSnapshot {
    fn from(value: FfiEmulatorSnapshot) -> Self {
        Self {
            id: value.id,
            name: value.name,
            created_at: value.created_at,
            size_bytes: value.size_bytes,
            status: SnapshotStatus::parse(&value.status),
        }
    }
}
