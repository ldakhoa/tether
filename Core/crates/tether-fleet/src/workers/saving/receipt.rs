//! The worker's taken request cannot itself prove which booking originally asked for the
//! copy. Keep the supervisor's own record in the locked slot, outside the worker's state.
//! A live save holds both files open. After a restart it must still find the same pair.

use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

use rustix::fs::{AtFlags, CWD, Mode, OFlags, fstat, fsync, openat, unlinkat};
use serde::{Deserialize, Serialize};
use tether_fleet_client::worker::private_dir;

use super::{LIMIT, Request, SlotRecord, Stage, WorkersFile, reason, recover, store};
use crate::workers::marker;

pub(super) const NAME: &str = "save-claim.json";

type Identity = [u64; 2];

fn identity(fd: impl AsFd) -> Option<Identity> {
    let stat = fstat(fd).ok()?;
    Some([stat.st_dev as u64, stat.st_ino as u64])
}

fn directory(path: &Path) -> Option<Identity> {
    identity(private_dir(CWD, path).ok()?)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    version: u8,
    slot: u8,
    supervisor: Identity,
    state: Identity,
    pool: Identity,
    place: u8,
    place_dir: Identity,
    taken: Identity,
    receipt: Identity,
    request: Request,
}

impl Claim {
    // Check for an edit to the record itself, including an otherwise valid save id.
    fn check(&self) -> Option<String> {
        Some(tether_service::digest(&serde_json::to_vec(self).ok()?))
    }

    fn belongs_to(&self, file: &WorkersFile, slot: u8) -> bool {
        self.version == 1
            && self.slot == slot
            && (1..=marker::POOL_SLOTS).contains(&self.place)
            && directory(&file.slot_dir(slot)) == Some(self.supervisor)
            && directory(&file.daemon_state(slot)) == Some(self.state)
            && directory(&file.pool) == Some(self.pool)
            && directory(&file.pool.join(self.place.to_string())) == Some(self.place_dir)
    }
}

pub(super) struct Receipt<'a> {
    claim: Claim,
    opened: store::WorkerFile<'a>,
}

impl Receipt<'_> {
    pub(super) fn request(self) -> Request {
        self.claim.request
    }

    pub(super) fn matches(
        &self,
        record: &SlotRecord,
        request: &Request,
        taken: &store::WorkerFile<'_>,
    ) -> bool {
        self.claim.request == *request
            && identity(&taken.file) == Some(self.claim.taken)
            && record
                .pool_slot
                .as_ref()
                .is_none_or(|place| *place == self.claim.place.to_string())
    }

    pub(super) fn unchanged(&self, file: &WorkersFile, slot: u8) -> bool {
        self.claim.belongs_to(file, slot) && self.opened.unchanged()
    }
}

/// A missing receipt may predate supervisor receipts. A malformed one is never absence.
pub(super) fn load<'a>(
    path: &'a Path,
    file: &WorkersFile,
    slot: u8,
) -> Result<Option<Receipt<'a>>, &'static str> {
    let Some(opened) = store::WorkerFile::open(path, false).map_err(|_| reason::MISMATCH)? else {
        return Ok(None);
    };
    let bytes = opened.snapshot(LIMIT).map_err(|_| reason::MISMATCH)?;
    let (claim, check): (Claim, String) =
        serde_json::from_slice(&bytes).map_err(|_| reason::MISMATCH)?;
    let request = serde_json::to_vec(&claim.request).map_err(|_| reason::MISMATCH)?;
    if !claim.belongs_to(file, slot)
        || identity(&opened.file) != Some(claim.receipt)
        || claim.check() != Some(check)
        || Request::parse(&request).is_none()
        || claim.request.stage != Stage::Ready
        || claim.request.reason.is_some()
        || !recover::is_uuid(&claim.request.generation)
        || !opened.unchanged()
    {
        return Err(reason::MISMATCH);
    }
    Ok(Some(Receipt { claim, opened }))
}

/// The state and pool place are locked. Nothing may be copied until the supervisor's
/// record and its directory entry are durable. Never replace an earlier claim.
pub(super) fn create<'a>(
    path: &'a Path,
    file: &WorkersFile,
    slot: u8,
    request: &Request,
    taken: &store::WorkerFile<'_>,
) -> Option<Receipt<'a>> {
    let dir = private_dir(CWD, &file.slot_dir(slot)).ok()?;
    let state = file.daemon_state(slot);
    let reservation = marker::for_state(&file.pool, &state).ok()??;
    let fd = openat(
        &dir,
        NAME,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .ok()?;
    let mut output = std::fs::File::from(fd);
    let claim = Claim {
        version: 1,
        slot,
        supervisor: identity(&dir)?,
        state: directory(&state)?,
        pool: directory(&file.pool)?,
        place: reservation.pool_slot,
        place_dir: [reservation.slot.dev, reservation.slot.ino],
        taken: identity(&taken.file)?,
        receipt: identity(&output)?,
        request: request.clone(),
    };
    let bytes = serde_json::to_vec(&(&claim, claim.check()?)).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    output.write_all(&bytes).ok()?;
    output.sync_all().ok()?;
    fsync(&dir).ok()?;
    let receipt = load(path, file, slot).ok()??;
    (receipt.claim.receipt == claim.receipt).then_some(receipt)
}

/// Leave an unrecognized entry alone. Remove the proof last, only after the worker's
/// claim is durably gone from the original state directory.
pub(super) fn forget(file: &WorkersFile, slot: u8, owner: &OwnedFd, state: &OwnedFd) {
    let path = file.slot_dir(slot).join(NAME);
    if let Ok(Some(receipt)) = load(&path, file, slot)
        && identity(owner) == Some(receipt.claim.supervisor)
        && identity(state) == Some(receipt.claim.state)
        && fsync(state).is_ok()
        && receipt.opened.unchanged()
        && unlinkat(owner, NAME, AtFlags::empty()).is_ok()
    {
        let _ = fsync(owner);
    }
}
