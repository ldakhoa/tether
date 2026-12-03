//! Clock offset, round-trip time and frame statistics, for the client's status line and the
//! feedback it sends the host.

use std::collections::VecDeque;

/// Estimates the host clock from ping/pong exchanges (as NTP does): the sample with the lowest
/// round trip among the recent ones gives the most trustworthy offset.
#[derive(Debug, Default, Clone)]
pub struct ClockSync {
    samples: VecDeque<(u64, i64)>,
}

const CLOCK_SAMPLES: usize = 16;

impl ClockSync {
    /// Records one exchange: the client sent at `sent_us`, the host answered at `host_us`, the
    /// answer arrived at `received_us` (client clock).
    pub fn record(&mut self, sent_us: u64, host_us: u64, received_us: u64) {
        if received_us < sent_us {
            return;
        }
        let rtt = received_us - sent_us;
        let midpoint = sent_us as i128 + i128::from(rtt / 2);
        let offset = (host_us as i128 - midpoint) as i64;
        if self.samples.len() == CLOCK_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back((rtt, offset));
    }

    fn best(&self) -> Option<(u64, i64)> {
        self.samples.iter().copied().min_by_key(|(rtt, _)| *rtt)
    }

    /// Host clock minus client clock, microseconds.
    pub fn offset_us(&self) -> Option<i64> {
        self.best().map(|(_, offset)| offset)
    }

    pub fn round_trip_us(&self) -> Option<u64> {
        self.samples.back().map(|(rtt, _)| *rtt)
    }

    /// Converts a host timestamp to the client clock.
    pub fn to_client_time(&self, host_us: u64) -> Option<u64> {
        let offset = self.offset_us()?;
        u64::try_from(host_us as i128 - i128::from(offset)).ok()
    }
}

/// Frames per second and capture-to-display latency over a sliding window.
#[derive(Debug, Clone)]
pub struct FrameStats {
    window_us: u64,
    /// (displayed at, latency) for each frame in the window.
    frames: VecDeque<(u64, Option<u64>)>,
    bytes: VecDeque<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameStatsSnapshot {
    pub fps: f64,
    pub latency_median_ms: Option<f64>,
    pub latency_p95_ms: Option<f64>,
    pub bitrate_bps: f64,
}

impl Default for FrameStats {
    fn default() -> Self {
        FrameStats::new(1_000_000)
    }
}

impl FrameStats {
    pub fn new(window_us: u64) -> Self {
        FrameStats {
            window_us,
            frames: VecDeque::new(),
            bytes: VecDeque::new(),
        }
    }

    pub fn record_frame(&mut self, displayed_us: u64, latency_us: Option<u64>, size_bytes: u64) {
        self.frames.push_back((displayed_us, latency_us));
        self.bytes.push_back((displayed_us, size_bytes));
        self.trim(displayed_us);
    }

    fn trim(&mut self, now_us: u64) {
        let cutoff = now_us.saturating_sub(self.window_us);
        while self.frames.front().is_some_and(|(at, _)| *at < cutoff) {
            self.frames.pop_front();
        }
        while self.bytes.front().is_some_and(|(at, _)| *at < cutoff) {
            self.bytes.pop_front();
        }
    }

    pub fn snapshot(&mut self, now_us: u64) -> FrameStatsSnapshot {
        self.trim(now_us);
        let seconds = self.window_us as f64 / 1_000_000.0;
        let mut latencies: Vec<u64> = self
            .frames
            .iter()
            .filter_map(|(_, latency)| *latency)
            .collect();
        latencies.sort_unstable();
        let percentile = |p: f64| -> Option<f64> {
            if latencies.is_empty() {
                return None;
            }
            let index = ((latencies.len() - 1) as f64 * p).round() as usize;
            Some(latencies[index] as f64 / 1000.0)
        };
        FrameStatsSnapshot {
            fps: self.frames.len() as f64 / seconds,
            latency_median_ms: percentile(0.5),
            latency_p95_ms: percentile(0.95),
            bitrate_bps: self.bytes.iter().map(|(_, size)| *size).sum::<u64>() as f64 * 8.0
                / seconds,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_comes_from_the_fastest_exchange() {
        let mut sync = ClockSync::default();
        // Host clock is 5 s ahead. A slow exchange with asymmetric delay, then a fast one.
        sync.record(1_000_000, 6_000_000 + 40_000, 1_100_000);
        sync.record(2_000_000, 7_000_000 + 1_000, 2_002_000);
        assert_eq!(sync.offset_us(), Some(5_000_000));
        assert_eq!(sync.round_trip_us(), Some(2_000));
        assert_eq!(sync.to_client_time(7_500_000), Some(2_500_000));
    }

    #[test]
    fn stats_cover_the_window() {
        let mut stats = FrameStats::new(1_000_000);
        for frame in 0..90u64 {
            let at = frame * 16_667;
            stats.record_frame(at, Some(30_000 + frame * 100), 10_000);
        }
        let snapshot = stats.snapshot(90 * 16_667);
        assert!((snapshot.fps - 60.0).abs() <= 1.0, "{}", snapshot.fps);
        let median = snapshot.latency_median_ms.unwrap();
        assert!(median > 30.0 && median < 40.0, "{median}");
        assert!(snapshot.latency_p95_ms.unwrap() >= median);
        assert!((snapshot.bitrate_bps - 60.0 * 80_000.0).abs() < 100_000.0);
    }
}
