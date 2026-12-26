//! Chooses the encoder's target bitrate from how the link keeps up.
//!
//! Back off by a quarter when data piles up in the host's send queue, the client reports a
//! backlog or drops, or its frames come later than they did: what waits in the network's own
//! buffers shows only there. Probe for a quarter more bandwidth per clear second, but slowly near
//! the rate that last filled the link, which would only fill it again. A second in which no frame
//! came says nothing of the link, so it neither raises the target past that rate nor forgets it. The
//! starting point scales with the picture size and frame rate.
//!
//! A client that acknowledges frames says much more (`flight.rs`): how much is on its way,
//! which bounds what the host adds to it, and the rate the link carries once it is full, which the
//! target then drops to at once. Its frames, not the host's send queue, tell of the link then.

use std::collections::VecDeque;

use crate::flight::{Finding, Flight};

#[derive(Debug, Clone)]
pub struct BitrateController {
    min_bps: u32,
    max_bps: u32,
    current_bps: u32,
    last_change_us: u64,
    /// The rate that last filled the link, until the target is well past it.
    filled_at_bps: Option<u32>,
    last_congested_us: u64,
    /// The client's last reported latencies, oldest first.
    latencies_ms: VecDeque<f32>,
    /// What is on its way to a client that acknowledges frames.
    flight: Option<Flight>,
}

/// What the host observed since the last call.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LinkObservation {
    /// Bytes written but not yet accepted by the network stack.
    pub send_queue_bytes: u64,
    /// Bytes the client says it has not processed yet.
    pub client_backlog_bytes: u64,
    pub client_dropped_frames: u32,
    /// How long after their capture the client's frames came, or 0 when it has not said since the
    /// last call.
    pub client_latency_ms: f32,
    /// Whether the client has said since the last call that no frame came in the time it reports on.
    pub client_idle: bool,
}

const DECREASE_INTERVAL_US: u64 = 250_000;
const INCREASE_INTERVAL_US: u64 = 1_000_000;
/// A send queue shorter than this, about a keyframe on a slow link, is no congestion.
const MIN_QUEUE_LIMIT_BYTES: u64 = 48 * 1024;
/// Frames later than the quickest of the recent reports by more than this wait somewhere.
const LATE_MS: f32 = 100.0;
/// The reports, one a second, among which the quickest is looked for: a link whose delay has
/// changed for good is measured against its own delay a minute later.
const LATENCY_REPORTS: usize = 60;
/// Congestion this soon after the last is still the same: the link was full at the lowest of the
/// rates tried.
const SAME_CONGESTION_US: u64 = 3_000_000;
/// The part of what the link carries that a full link's target drops to, which leaves room for
/// what waits to drain.
const PART_OF_CARRIED: f64 = 0.85;
/// The client's reports, one a second, speak of frames this old at most.
const REPORTED_US: u64 = 2_000_000;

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
            filled_at_bps: None,
            last_congested_us: 0,
            latencies_ms: VecDeque::new(),
            flight: None,
        }
    }

    /// Follows the frames on their way to a client that acknowledges them.
    pub fn follow_acknowledgements(&mut self) {
        self.flight = Some(Flight::new());
    }

    /// A frame of `bytes` goes to the client now.
    pub fn sent(&mut self, sequence: u64, bytes: u64, now_us: u64) {
        if let Some(flight) = &mut self.flight {
            flight.sent(sequence, bytes, now_us);
        }
    }

    /// The client has every frame up to `sequence`. Returns the new target when it changed.
    pub fn acknowledged(&mut self, sequence: u64, now_us: u64) -> Option<u32> {
        let target = self.current_bps;
        let finding = self
            .flight
            .as_mut()?
            .acknowledged(sequence, target, now_us)?;
        let carried = match finding {
            Finding::Carries(bps) => bps,
            Finding::HasRoom => {
                self.latencies_ms.clear();
                self.filled_at_bps = None;
                return None;
            }
        };
        self.filled_at_bps = Some(carried.min(u64::from(self.max_bps)) as u32);
        self.last_congested_us = now_us;
        self.last_change_us = now_us;
        let next = ((carried as f64 * PART_OF_CARRIED) as u32)
            .clamp(self.min_bps, self.current_bps.max(self.min_bps));
        (next != self.current_bps).then(|| {
            self.current_bps = next;
            next
        })
    }

    /// Whether another frame would only wait behind those on their way to the client.
    pub fn holds_frames(&self, now_us: u64) -> bool {
        self.flight
            .as_ref()
            .is_some_and(|flight| flight.is_full(now_us))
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

    /// The most bytes the host should let wait in its send queue: a tenth of a second of the
    /// target. Beyond it `observe` counts the link as congested, so a host that holds frames back
    /// at this limit also has its target lowered.
    pub fn queue_limit_bytes(&self) -> u64 {
        (u64::from(self.current_bps) / 8 / 10).max(MIN_QUEUE_LIMIT_BYTES)
    }

    /// Returns the new target when it changed.
    pub fn observe(&mut self, now_us: u64, observation: LinkObservation) -> Option<u32> {
        // A send queue and late frames are the link's doing. Acknowledgements tell those apart from
        // a stall that has passed and answer with the right rate; frames that came in time by them
        // and are late at the client all the same are the client's own.
        let link_told = self
            .flight
            .as_ref()
            .is_some_and(|flight| flight.was_late(now_us, REPORTED_US));
        let queued = observation.send_queue_bytes > self.queue_limit_bytes();
        let congested = (queued && self.flight.is_none())
            || observation.client_backlog_bytes > self.queue_limit_bytes()
            || observation.client_dropped_frames > 0
            || (self.is_late(observation.client_latency_ms) && !link_told);
        let since = now_us.saturating_sub(self.last_change_us);
        let next = if congested && since >= DECREASE_INTERVAL_US {
            self.note_congestion(now_us);
            (self.current_bps as f64 * 0.75) as u32
        } else if observation.client_idle && self.filled_at_bps.is_some() {
            // A still screen loads no link: only frames can show that it carries more by now.
            return None;
        } else if !congested
            && since >= INCREASE_INTERVAL_US
            && !self
                .flight
                .as_ref()
                .is_some_and(|flight| flight.is_late(now_us) || flight.is_full(now_us))
        {
            self.raised()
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

    /// Whether the client's frames come later than they lately could.
    fn is_late(&mut self, latency_ms: f32) -> bool {
        if !latency_ms.is_finite() || latency_ms <= 0.0 {
            return false;
        }
        if self.latencies_ms.len() == LATENCY_REPORTS {
            self.latencies_ms.pop_front();
        }
        self.latencies_ms.push_back(latency_ms);
        let quickest = self.latencies_ms.iter().copied().fold(latency_ms, f32::min);
        latency_ms > quickest + LATE_MS
    }

    fn note_congestion(&mut self, now_us: u64) {
        let same = now_us.saturating_sub(self.last_congested_us) < SAME_CONGESTION_US;
        self.filled_at_bps = Some(match self.filled_at_bps {
            Some(bps) if same => bps.min(self.current_bps),
            _ => self.current_bps,
        });
        self.last_congested_us = now_us;
    }

    /// The target after a clear second: a quarter more, but from 85 % of the rate that filled the
    /// link only 4 %, until a tenth past it shows that the link now carries more.
    fn raised(&mut self) -> u32 {
        let current = f64::from(self.current_bps);
        let quarter_more = current * 1.25;
        let Some(filled_at) = self.filled_at_bps.map(f64::from) else {
            return quarter_more as u32;
        };
        if current > filled_at * 1.1 {
            self.filled_at_bps = None;
            return quarter_more as u32;
        }
        quarter_more.min((filled_at * 0.85).max(current * 1.04)) as u32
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
        let raised = controller.observe(2_250_000, clear).unwrap();
        assert!(raised > lower, "{raised}");
    }

    /// Clear seconds from `from_s`, until the target passes `bps`. Returns how many.
    fn clear_seconds_to(controller: &mut BitrateController, from_s: u64, bps: u32) -> u64 {
        for second in 0..200 {
            if controller.bitrate_bps() > bps {
                return second;
            }
            controller.observe((from_s + second) * 1_000_000, LinkObservation::default());
        }
        panic!("still at {} b/s", controller.bitrate_bps());
    }

    #[test]
    fn comes_back_quickly_to_just_under_the_rate_that_filled_the_link_and_slowly_past_it() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        controller.start_at(20_000_000);
        let congested = LinkObservation {
            send_queue_bytes: 10_000_000,
            ..Default::default()
        };
        assert_eq!(controller.observe(1_000_000, congested), Some(15_000_000));
        assert_eq!(controller.observe(1_250_000, congested), Some(11_250_000));
        // The link was full at 15 Mb/s already, so 12.75 is quick to reach.
        assert!(clear_seconds_to(&mut controller, 3, 12_700_000) <= 2);
        let to_the_same_rate = clear_seconds_to(&mut controller, 6, 15_000_000);
        assert!((4..=8).contains(&to_the_same_rate), "{to_the_same_rate}");
        // A link that carries more after all is soon used in full.
        assert!(clear_seconds_to(&mut controller, 20, 60_000_000) <= 10);
    }

    #[test]
    fn seconds_without_frames_keep_the_rate_that_filled_the_link() {
        let second = |second: u64| second * 1_000_000;
        let idle = LinkObservation {
            client_idle: true,
            ..Default::default()
        };
        let congested = LinkObservation {
            send_queue_bytes: 10_000_000,
            ..Default::default()
        };
        let mut controller = BitrateController::new(1206, 2622, 60);
        controller.start_at(8_000_000);
        assert_eq!(controller.observe(second(1), congested), Some(6_000_000));
        let mut moving = controller.clone();
        for at in 2..62 {
            assert_eq!(controller.observe(second(at), idle), None);
            moving.observe(second(at), LinkObservation::default());
        }
        assert_eq!(controller.bitrate_bps(), 6_000_000);
        assert_eq!(moving.bitrate_bps(), 80_000_000);

        // Frames again: at once to 85 % of the rate that filled the link, and slowly past it.
        controller.observe(second(62), LinkObservation::default());
        assert_eq!(controller.bitrate_bps(), 6_800_000);
        controller.observe(second(63), LinkObservation::default());
        assert_eq!(controller.bitrate_bps(), 7_072_000);
        // An idle second is no excuse for a queue.
        let queued = LinkObservation {
            client_idle: true,
            ..congested
        };
        assert_eq!(controller.observe(second(64), queued), Some(5_304_000));
    }

    #[test]
    fn seconds_without_frames_raise_the_target_while_nothing_has_filled_the_link() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        controller.start_at(8_000_000);
        let idle = LinkObservation {
            client_idle: true,
            ..Default::default()
        };
        assert_eq!(controller.observe(1_000_000, idle), Some(10_000_000));
    }

    #[test]
    fn backs_off_when_frames_wait_in_the_networks_own_buffers() {
        let mut controller = BitrateController::new(1206, 2622, 60);
        let late_by = |client_latency_ms| LinkObservation {
            client_latency_ms,
            ..Default::default()
        };
        let mut second = 0;
        let mut observe = |controller: &mut BitrateController, latency_ms| {
            second += 1;
            let before = controller.bitrate_bps();
            controller.observe(second * 1_000_000, late_by(latency_ms));
            controller.bitrate_bps() as f64 / before as f64
        };
        // The link's own delay, however long, is not congestion, nor is a little more.
        assert!(observe(&mut controller, 180.0) > 1.0);
        assert!(observe(&mut controller, 250.0) > 1.0);
        assert!((observe(&mut controller, 400.0) - 0.75).abs() < 0.001);
        // No frames in a second say nothing, and neither does nonsense.
        assert!(observe(&mut controller, 0.0) > 1.0);
        assert!(observe(&mut controller, f32::NAN) > 1.0);
        // A route that is longer from now on is the link's own delay a minute later.
        for _ in 0..LATENCY_REPORTS {
            observe(&mut controller, 400.0);
        }
        assert!(observe(&mut controller, 400.0) > 1.0);
    }

    #[test]
    fn a_queue_at_the_hosts_limit_is_no_congestion_and_one_past_it_is_at_every_rate() {
        for bps in [500_000, 2_000_000, 8_000_000, 30_000_000, 80_000_000] {
            let mut controller = BitrateController::new(1206, 2622, 60);
            controller.start_at(bps);
            let limit = controller.queue_limit_bytes();
            let queued = |send_queue_bytes| LinkObservation {
                send_queue_bytes,
                ..Default::default()
            };
            let lower = controller.clone().observe(1_000_000, queued(limit + 1));
            assert!(lower.unwrap_or(bps) < bps || bps == 500_000, "{bps}");
            let higher = controller.observe(1_000_000, queued(limit));
            assert!(higher.unwrap_or(bps) >= bps, "{bps}");
        }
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
