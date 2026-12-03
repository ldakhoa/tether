//! Chooses the encoder's target bitrate from how the link keeps up.
//!
//! Additive increase, multiplicative decrease: back off by a quarter when data piles up in the
//! host's send queue or the client reports a backlog or drops, creep up by 8% per second while
//! everything flows. The starting point scales with the picture size and frame rate.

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
        let max_bps = 40_000_000;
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
            (self.current_bps as f64 * 1.08) as u32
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
    fn backs_off_under_congestion_and_recovers() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        let start = controller.bitrate_bps();
        let congested = LinkObservation {
            send_queue_bytes: 10_000_000,
            ..Default::default()
        };
        let lower = controller.observe(1_000_000, congested).unwrap();
        assert!(lower < start);
        // Not again within the decrease interval.
        assert_eq!(controller.observe(1_100_000, congested), None);
        let mut now = 1_000_000;
        for _ in 0..10 {
            now += 1_000_000;
            controller.observe(now, LinkObservation::default());
        }
        assert!(controller.bitrate_bps() > lower);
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
