//! Chooses the encoder's target bitrate from how the link keeps up.
//!
//! Back off by a quarter when data piles up in the host's send queue or the client reports a
//! backlog or drops. Probe for a quarter more bandwidth per clear second. The starting point
//! scales with the picture size and frame rate.

#[derive(Debug, Clone)]
pub struct BitrateController {
    min_bps: u32,
    max_bps: u32,
    current_bps: u32,
    last_change_us: u64,
}

/// What the host observed since the last call.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LinkObservation {
    /// Bytes written but not yet accepted by the network stack.
    pub send_queue_bytes: u64,
    /// Bytes the client says it has not processed yet.
    pub client_backlog_bytes: u64,
    pub client_dropped_frames: u32,
}

const DECREASE_INTERVAL_US: u64 = 250_000;
const INCREASE_INTERVAL_US: u64 = 1_000_000;

impl BitrateController {
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        let pixels_per_second = u64::from(width) * u64::from(height) * u64::from(fps.max(1));
        // About 0.06 bits per pixel suits screen content with H.264 at low latency.
        let start = (pixels_per_second as f64 * 0.06) as u64;
        let min_bps = 500_000;
        let max_bps = 80_000_000;
        BitrateController {
            min_bps,
            max_bps,
            current_bps: start.clamp(u64::from(min_bps), 16_000_000) as u32,
            last_change_us: 0,
        }
    }

    pub fn bitrate_bps(&self) -> u32 {
        self.current_bps
    }

    pub fn set_ceiling(&mut self, bps: u32) {
        self.max_bps = bps.clamp(self.min_bps, 80_000_000);
        self.current_bps = self.current_bps.min(self.max_bps);
    }

    /// Starts from `bps` instead of the guess from the picture size: what another stream over
    /// the same link has found it carries, when a stream is started again at another size.
    pub fn start_at(&mut self, bps: u32) {
        self.current_bps = bps.clamp(self.min_bps, self.max_bps);
    }

    /// Returns the new target when it changed.
    pub fn observe(&mut self, now_us: u64, observation: LinkObservation) -> Option<u32> {
        let bytes_per_frame_budget = u64::from(self.current_bps / 8 / 30).max(1);
        let congested = observation.send_queue_bytes > 3 * bytes_per_frame_budget
            || observation.client_backlog_bytes > 3 * bytes_per_frame_budget
            || observation.client_dropped_frames > 0;
        let since = now_us.saturating_sub(self.last_change_us);
        let next = if congested && since >= DECREASE_INTERVAL_US {
            (self.current_bps as f64 * 0.75) as u32
        } else if !congested && since >= INCREASE_INTERVAL_US {
            self.current_bps + self.current_bps / 4
        } else {
            return None;
        };
        let next = next.clamp(self.min_bps, self.max_bps);
        self.last_change_us = now_us;
        if next == self.current_bps {
            return None;
        }
        self.current_bps = next;
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_from_the_picture_size() {
        let phone = BitrateController::new(1206, 2622, 60).bitrate_bps();
        assert!((8_000_000..=16_000_000).contains(&phone), "{phone}");
        assert_eq!(BitrateController::new(10, 10, 1).bitrate_bps(), 500_000);
    }

    #[test]
    fn operator_limit_survives_replacement_and_still_backs_off() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        controller.set_ceiling(2_000_000);
        assert_eq!(controller.bitrate_bps(), 2_000_000);
        controller.start_at(20_000_000);
        assert_eq!(controller.bitrate_bps(), 2_000_000);
        let busy = LinkObservation {
            client_dropped_frames: 1,
            ..Default::default()
        };
        assert_eq!(controller.observe(1_000_000, busy), Some(1_500_000));
        for second in 2..8 {
            controller.observe(second * 1_000_000, LinkObservation::default());
        }
        assert_eq!(controller.bitrate_bps(), 2_000_000);
        controller.set_ceiling(0);
        assert_eq!(controller.bitrate_bps(), 500_000);
    }

    #[test]
    fn backs_off_under_congestion_and_recovers() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        let start = controller.bitrate_bps();
        let congested = LinkObservation {
            send_queue_bytes: 10_000_000,
            ..Default::default()
        };
        let lower = controller.observe(1_000_000, congested).unwrap();
        assert_eq!(lower, start * 3 / 4);
        assert_eq!(controller.observe(1_249_999, congested), None);
        let lower = controller.observe(1_250_000, congested).unwrap();
        let clear = LinkObservation::default();
        assert_eq!(controller.observe(2_249_999, clear), None);
        assert_eq!(
            controller.observe(2_250_000, clear),
            Some(lower + lower / 4)
        );
    }

    #[test]
    fn reaches_the_ceiling_after_eight_clear_seconds_from_sixteen_megabits() {
        let mut controller = BitrateController::new(2008, 2852, 60);
        assert_eq!(controller.bitrate_bps(), 16_000_000);
        for second in 1..=8 {
            controller.observe(second * INCREASE_INTERVAL_US, LinkObservation::default());
        }
        assert_eq!(controller.bitrate_bps(), 80_000_000);
    }

    #[test]
    fn starts_where_another_stream_over_the_link_got_to() {
        let mut controller = BitrateController::new(552, 1202, 60);
        controller.start_at(40_000_000);
        assert_eq!(controller.bitrate_bps(), 40_000_000);
        // Within the bounds, and adapting from there as from any start.
        controller.start_at(u32::MAX);
        assert_eq!(controller.bitrate_bps(), controller.max_bps);
        controller.start_at(1);
        assert_eq!(controller.bitrate_bps(), 500_000);
        controller.start_at(20_000_000);
        let congested = LinkObservation {
            client_backlog_bytes: 10_000_000,
            ..Default::default()
        };
        assert_eq!(controller.observe(1_000_000, congested), Some(15_000_000));
    }

    #[test]
    fn stays_within_bounds() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        let drop = LinkObservation {
            client_dropped_frames: 3,
            ..Default::default()
        };
        for step in 1..100u64 {
            controller.observe(step * 1_000_000, drop);
        }
        assert_eq!(controller.bitrate_bps(), 500_000);
    }
}
