//! Failed local comparisons belong to the host that saw them, not to an artifact path.
//! Retain only a random receipt and the digest of its device registration and source.
use std::{collections::VecDeque, sync::Mutex};
use uuid::Uuid;

const LIMIT: usize = 4096;

#[derive(Default)]
pub(crate) struct Receipts(Mutex<VecDeque<(Uuid, String)>>);

impl Receipts {
    /// A lost reply never restores a claim. Restart and eviction also fail closed.
    pub(crate) fn issue_or_claim(&self, binding: String, claim: Option<Uuid>) -> Option<Uuid> {
        if binding.len() != 64 || !binding.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut active = self.0.lock().ok()?;
        if let Some(receipt) = claim {
            let index = active
                .iter()
                .position(|(id, key)| *id == receipt && *key == binding)?;
            active.remove(index);
            return Some(receipt);
        }
        if active.len() == LIMIT {
            active.pop_front();
        }
        let receipt = Uuid::new_v4();
        active.push_back((receipt, binding));
        Some(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_concurrent_retry_can_claim_a_receipt() {
        let host = Receipts::default();
        let key = "a".repeat(64);
        let claim = host.issue_or_claim(key.clone(), None).unwrap();
        assert!(host.issue_or_claim("b".repeat(64), Some(claim)).is_none());
        assert!(
            Receipts::default()
                .issue_or_claim(key.clone(), Some(claim))
                .is_none()
        );
        std::thread::scope(|scope| {
            let retry = || host.issue_or_claim(key.clone(), Some(claim));
            let first = scope.spawn(retry);
            let second = scope.spawn(retry);
            assert_ne!(
                first.join().unwrap().is_some(),
                second.join().unwrap().is_some()
            );
        });
        assert!(host.issue_or_claim(key, Some(claim)).is_none());
    }
}
