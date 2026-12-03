//! Protocol versions and their negotiation.
//!
//! The first bytes of each hello are fixed forever: the magic `TTHR`, then the lowest and highest
//! version the sender speaks (big-endian `u16`s). A peer reads only those to choose the highest
//! common version or reject with [`crate::Rejection::VersionMismatch`], so any future version can
//! still tell an old peer why they cannot talk.

use serde::{Deserialize, Serialize};

/// The version this build speaks best.
pub const PROTOCOL_VERSION: u16 = 1;
/// The oldest version this build still speaks.
pub const MIN_PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRange {
    pub min: u16,
    pub max: u16,
}

impl VersionRange {
    pub const CURRENT: VersionRange = VersionRange {
        min: MIN_PROTOCOL_VERSION,
        max: PROTOCOL_VERSION,
    };

    /// The highest version both ranges contain.
    pub fn negotiate(self, other: VersionRange) -> Option<u16> {
        let high = self.max.min(other.max);
        let low = self.min.max(other.min);
        (low <= high && self.min <= self.max && other.min <= other.max).then_some(high)
    }
}

impl Default for VersionRange {
    fn default() -> Self {
        Self::CURRENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_highest_common_version() {
        let ours = VersionRange { min: 1, max: 3 };
        assert_eq!(ours.negotiate(VersionRange { min: 2, max: 5 }), Some(3));
        assert_eq!(ours.negotiate(VersionRange { min: 1, max: 1 }), Some(1));
    }

    #[test]
    fn refuses_disjoint_or_inverted_ranges() {
        let ours = VersionRange { min: 1, max: 1 };
        assert_eq!(ours.negotiate(VersionRange { min: 2, max: 2 }), None);
        assert_eq!(ours.negotiate(VersionRange { min: 1, max: 0 }), None);
    }
}
