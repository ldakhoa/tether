use super::Reason;
use serde::{Deserialize, Serialize};

/// Minutes since local midnight, start inclusive and end exclusive. A smaller end means
/// the following morning. Equal endpoints are invalid, never an implicit all-day window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub zone: String,
    pub start: u16,
    pub end: u16,
}

/// The caller supplies a conversion for the requested zone, including the next instant
/// that could invalidate the offset. Never extrapolate it over a clock change. All time
/// comparisons and elapsed intervals outside this module use Unix seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    pub now: u64,
    pub zone: String,
    pub offset_minutes: i16,
    pub valid_until: u64,
}

impl Window {
    pub(super) fn valid(&self) -> bool {
        !self.zone.trim().is_empty()
            && self.start < 1440
            && self.end < 1440
            && self.start != self.end
    }

    pub(super) fn check(&self, time: &Clock, required: u64) -> Result<(), Reason> {
        if time.zone != self.zone
            || time.valid_until <= time.now
            || time.offset_minutes.unsigned_abs() > 14 * 60
            || (self.zone == "UTC" && time.offset_minutes != 0)
        {
            return Err(Reason::InvalidClock);
        }
        const DAY: i64 = 86_400;
        let local =
            ((time.now % DAY as u64) as i64 + i64::from(time.offset_minutes) * 60).rem_euclid(DAY);
        let start = i64::from(self.start) * 60;
        let duration = (i64::from(self.end) * 60 - start).rem_euclid(DAY);
        let elapsed = (local - start).rem_euclid(DAY);
        if elapsed >= duration {
            return Err(Reason::OutsideWindow);
        }
        let remaining = ((duration - elapsed) as u64).min(time.valid_until - time.now);
        if remaining < required {
            return Err(Reason::TooLittleTime);
        }
        Ok(())
    }
}
