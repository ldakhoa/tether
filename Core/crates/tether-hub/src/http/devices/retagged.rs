//! What becomes of a request that waits when an administrator gives devices other tags from the
//! hub, or changes the device pools. A device pool or the request itself may have chosen the
//! device by its tags, so the hub asks again at once and once more at the grant. A hold that runs
//! is never asked: it was granted by the tags and the pools of its time.
use super::{Code, HashSet, Shared, Target, Value, json, visible};

/// Why the request of token `hash` may not have `target` any more because the device's tags or the
/// device pools changed since it was listed, if so. `unmet` says what the request itself asks of a
/// device.
pub(super) fn check(
    shared: &Shared,
    hash: &str,
    real: bool,
    target: &Target,
    unmet: impl Fn(&Value) -> Option<Code>,
) -> Option<Code> {
    let tags = shared.tags_of(&target.host, &target.device)?;
    let before = &target.summary["tags"];
    let same = (before.is_null() && tags.is_empty()) || *before == json!(tags);
    if same && target.rules == shared.pool_rules() {
        return None;
    }
    let now = visible(shared, hash, real)
        .unwrap_or_default()
        .into_iter()
        .find(|now| (&now.host, &now.device) == (&target.host, &target.device));
    match now {
        // The token's pool gives it by a tag it has no more, or the pools no longer give it.
        None => Some(Code::PoolRefused),
        // Another listing of the device: the queue itself ends the request.
        Some(now) if now.revision != target.revision => None,
        Some(now) => unmet(&now.summary),
    }
}

/// Waits until the request may not have `target` any more, and says why. Never ends while it may.
pub(super) async fn no_longer(
    shared: &Shared,
    hash: &str,
    real: bool,
    target: &Target,
    unmet: impl Fn(&Value) -> Option<Code>,
) -> Code {
    // From before the first look, so that no change falls between the two.
    let mut changes = shared.tags_changed();
    loop {
        if let Some(code) = check(shared, hash, real, target, &unmet) {
            return code;
        }
        if changes.changed().await.is_err() {
            // The hub itself is going.
            return std::future::pending().await;
        }
    }
}

/// Which of `targets`, by their place, token `hash` is offered no more as they were listed.
pub(super) fn withdrawn<'a>(
    shared: &Shared,
    hash: &str,
    real: bool,
    targets: impl Iterator<Item = &'a Target>,
) -> HashSet<usize> {
    let now = visible(shared, hash, real).unwrap_or_default();
    targets
        .enumerate()
        .filter(|(_, target)| !now.iter().any(|now| now.identity() == target.identity()))
        .map(|(place, _)| place)
        .collect()
}
