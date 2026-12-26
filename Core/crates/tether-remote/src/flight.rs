//! What of a stream is on its way to the client, from the frames the client has acknowledged.
//!
//! The host's send queue shows only what the first socket has not taken. The rest of what waits is
//! in relays, in the kernel's buffers and in the network, where a slow link can hold many seconds
//! of video. A client that acknowledges frames ([`crate::ClientMessage::VideoAck`]) makes all of
//! it visible, on the host's clock alone: how long a frame took, how much was on the way with it,
//! and how fast the link takes frames while they queue.
//!
//! Two things come of it. The bytes on the way are bounded by a window, which doubles while frames
//! come in time and shrinks to what the link carries when they do not; while it is full, the host
//! encodes no picture. And when frames have been late for half a second, the rate at which they
//! came is the rate of the link.
//!
//! Frames are late on an uneven link too, or when only the acknowledgements are held up. Sending
//! less makes them no quicker there, which is how it shows: such a delay then counts as the link's
//! own, and the target rises again.

use std::collections::VecDeque;

/// Frames later than the quickest of the last minute by more than this wait somewhere.
const LATE_US: u64 = 100_000;
/// The window before the link has shown what it carries: about a keyframe.
const FIRST_WINDOW_BYTES: u64 = 48 * 1024;
const MIN_WINDOW_BYTES: u64 = 8 * 1024;
/// How long every frame has to be late before the link counts as full. A link that stops for a
/// moment delivers what it held all at once, which is over sooner.
const FULL_AFTER_US: u64 = 500_000;
/// How much later than the quickest an acknowledgement may be before the host stops adding to
/// what waits: longer than a lost packet takes to be sent again. On a long way it may be as late
/// as the way is long.
const MIN_PATIENCE_US: u64 = 200_000;
/// The seconds among which the quickest frame is looked for.
const QUICKEST_SECONDS: usize = 60;
/// How long a delay that sending less did not shorten counts as the link's own.
const OWN_DELAY_US: u64 = 60_000_000;

#[derive(Debug, Clone)]
struct Sent {
    sequence: u64,
    at_us: u64,
    bytes: u64,
    /// The bytes on the way once it was sent, its own included.
    on_the_way: u64,
}

/// Acknowledgements since the first of a run of late frames.
#[derive(Debug, Clone)]
struct LateRun {
    since_us: u64,
    bytes: u64,
    /// The time the link spent on those bytes.
    busy_us: u64,
    /// The delay of the quickest of them.
    quickest_us: u64,
}

/// What acknowledgements have shown of a link whose frames all came late.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Finding {
    /// It is full, at this many bits a second.
    Carries(u64),
    /// It is not full: frames are as late when less is sent. Its way has become longer, or takes
    /// uneven times.
    HasRoom,
}

#[derive(Debug, Clone)]
pub(crate) struct Flight {
    sent: VecDeque<Sent>,
    on_the_way: u64,
    window: u64,
    /// The quickest frame of each of the last seconds that had one: (second, delay).
    quickest_us: VecDeque<(u64, u64)>,
    last_ack_us: u64,
    last_late_us: Option<u64>,
    late: Option<LateRun>,
    /// Frames sent before this say nothing about the target chosen then.
    judged_us: u64,
    /// The rate last found, until frames come in time again.
    carried_bps: Option<u64>,
    /// A delay that is the link's own, and until when it counts as that.
    own_delay_us: Option<(u64, u64)>,
    /// Since when every frame has been about as quick as the quickest.
    quick_since_us: Option<u64>,
}

impl Flight {
    pub(crate) fn new() -> Self {
        Flight {
            sent: VecDeque::new(),
            on_the_way: 0,
            window: FIRST_WINDOW_BYTES,
            quickest_us: VecDeque::new(),
            last_ack_us: 0,
            last_late_us: None,
            late: None,
            judged_us: 0,
            carried_bps: None,
            own_delay_us: None,
            quick_since_us: None,
        }
    }

    pub(crate) fn sent(&mut self, sequence: u64, bytes: u64, now_us: u64) {
        self.on_the_way += bytes;
        self.sent.push_back(Sent {
            sequence,
            at_us: now_us,
            bytes,
            on_the_way: self.on_the_way,
        });
    }

    /// The client has `sequence` and all before it, sent at a target of `target_bps`.
    pub(crate) fn acknowledged(
        &mut self,
        sequence: u64,
        target_bps: u32,
        now_us: u64,
    ) -> Option<Finding> {
        if self.sent.back().is_none_or(|last| sequence > last.sequence) {
            return None;
        }
        let first_sent_us = self.sent.front()?.at_us;
        let mut bytes = 0;
        let mut newest = None;
        while let Some(frame) = self.sent.pop_front_if(|frame| frame.sequence <= sequence) {
            bytes += frame.bytes;
            newest = Some(frame);
        }
        let newest = newest?;
        self.on_the_way -= bytes;
        let delay = now_us.saturating_sub(newest.at_us);
        let known = self.quickest();
        let quickest = known.map_or(delay, |quickest| quickest.min(delay));
        self.note_delay(delay, now_us);
        let last_ack_us = std::mem::replace(&mut self.last_ack_us, now_us);

        if delay - quickest > LATE_US {
            self.quick_since_us = None;
        } else if now_us - *self.quick_since_us.get_or_insert(now_us) >= FULL_AFTER_US {
            // One quick frame among late ones is chance. These are not.
            self.own_delay_us = None;
            self.carried_bps = None;
        }
        let usual = quickest.max(self.own_delay(now_us));
        if delay.saturating_sub(usual) <= LATE_US {
            self.late = None;
            // The first one is measured against nothing but itself.
            if known.is_some() {
                self.window = self.window.max(newest.on_the_way * 2);
            }
            return None;
        }
        self.last_late_us = Some(now_us);
        if newest.at_us < self.judged_us {
            return None;
        }
        let Some(run) = &mut self.late else {
            self.late = Some(LateRun {
                since_us: now_us,
                bytes: 0,
                busy_us: 0,
                quickest_us: delay,
            });
            return None;
        };
        // The link began with these bytes when it was through with the last ones or when they
        // reached it, whichever came later.
        let began_us = last_ack_us.max(first_sent_us + quickest);
        run.quickest_us = run.quickest_us.min(delay);
        run.bytes += bytes;
        run.busy_us += now_us.saturating_sub(began_us);
        if now_us - run.since_us < FULL_AFTER_US || run.busy_us == 0 {
            return None;
        }
        let bps = run.bytes * 8_000_000 / run.busy_us;
        let run_quickest_us = run.quickest_us;
        self.late = None;
        self.judged_us = now_us;
        if self
            .carried_bps
            .take()
            .is_some_and(|before| u64::from(target_bps) < before || bps * 10 < before * 9)
        {
            // Less was sent than the link was found to carry, and that made nothing quicker.
            // The quickest of these frames has the least of what may still wait from before.
            self.own_delay_us = Some((run_quickest_us, now_us + OWN_DELAY_US));
            return Some(Finding::HasRoom);
        }
        self.carried_bps = Some(bps);
        self.window = (bps * (usual + LATE_US) / 8_000_000)
            .clamp(MIN_WINDOW_BYTES, self.window.max(MIN_WINDOW_BYTES));
        Some(Finding::Carries(bps))
    }

    /// Whether so much is on the way, or has been for so long, that another frame would only wait
    /// behind it.
    pub(crate) fn is_full(&self, now_us: u64) -> bool {
        if self.on_the_way > self.window {
            return true;
        }
        let (Some(oldest), Some(quickest)) = (self.sent.front(), self.quickest()) else {
            return false;
        };
        let usual = quickest.max(self.own_delay(now_us));
        now_us.saturating_sub(oldest.at_us) > usual + usual.max(MIN_PATIENCE_US)
    }

    /// Whether a frame came late in the `within_us` before `now_us`.
    pub(crate) fn was_late(&self, now_us: u64, within_us: u64) -> bool {
        self.last_late_us
            .is_some_and(|at| now_us.saturating_sub(at) < within_us)
    }

    /// Whether the last frame to arrive, not long ago, came late.
    pub(crate) fn is_late(&self, now_us: u64) -> bool {
        self.last_late_us == Some(self.last_ack_us) && self.was_late(now_us, 1_000_000)
    }

    /// The delay found to be the link's own, or 0.
    fn own_delay(&self, now_us: u64) -> u64 {
        self.own_delay_us
            .filter(|(_, until_us)| now_us < *until_us)
            .map_or(0, |(delay, _)| delay)
    }

    fn quickest(&self) -> Option<u64> {
        self.quickest_us.iter().map(|(_, delay)| *delay).min()
    }

    fn note_delay(&mut self, delay_us: u64, now_us: u64) {
        let second = now_us / 1_000_000;
        match self.quickest_us.back_mut() {
            Some((at, quickest)) if *at == second => *quickest = delay_us.min(*quickest),
            _ => self.quickest_us.push_back((second, delay_us)),
        }
        while self
            .quickest_us
            .front()
            .is_some_and(|(at, _)| *at + (QUICKEST_SECONDS as u64) < second)
        {
            self.quickest_us.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitrate::{BitrateController, LinkObservation};

    const TICK_US: u64 = 1_000_000 / 60;

    /// A mirror of a moving screen over a simulated link: 60 pictures a second, each of its share of
    /// the target, unless the host holds them back.
    struct Link {
        controller: BitrateController,
        /// Bits a second, and the delay of the way there and of the way back.
        carries: Box<dyn Fn(u64) -> u64>,
        way_us: Box<dyn Fn(u64) -> u64>,
        back_us: Box<dyn Fn(u64) -> u64>,
        now_us: u64,
        sequence: u64,
        /// When the link is through with what it was given.
        free_us: u64,
        /// When the host hears of a frame's arrival, and the frame.
        acks: VecDeque<(u64, u64)>,
        shown: Vec<Shown>,
        /// The client's own measurements, and when its report of them can be at the host.
        latencies_ms: Vec<(u64, f32)>,
        rates: Vec<(u64, u32)>,
    }

    struct Shown {
        sent_us: u64,
        delay_us: u64,
    }

    impl Link {
        fn new(
            carries: impl Fn(u64) -> u64 + 'static,
            way_us: impl Fn(u64) -> u64 + Copy + 'static,
            acknowledges: bool,
        ) -> Self {
            let mut controller = BitrateController::new(1206, 2622, 60);
            if acknowledges {
                controller.follow_acknowledgements();
            }
            Link {
                controller,
                carries: Box::new(carries),
                way_us: Box::new(way_us),
                back_us: Box::new(way_us),
                now_us: 1_000_000,
                sequence: 0,
                free_us: 0,
                acks: VecDeque::new(),
                shown: vec![],
                latencies_ms: vec![],
                rates: vec![],
            }
        }

        fn megabits(rate: u64) -> Self {
            Self::new(move |_| rate * 1_000_000, |_| 100_000, true)
        }

        fn run(&mut self, seconds: u64) -> &mut Self {
            let end = self.now_us + seconds * 1_000_000;
            let mut report = self.now_us + 1_000_000;
            while self.now_us < end {
                while let Some((_, sequence)) = self.acks.pop_front_if(|(at, _)| *at <= self.now_us)
                {
                    self.controller.acknowledged(sequence, self.now_us);
                }
                if self.now_us >= report {
                    report += 1_000_000;
                    let now = self.now_us;
                    let mut latest: Vec<f32> = self
                        .latencies_ms
                        .iter()
                        .filter(|(at, _)| *at <= now)
                        .map(|(_, latency)| *latency)
                        .collect();
                    self.latencies_ms.retain(|(at, _)| *at > now);
                    latest.sort_by(f32::total_cmp);
                    let observation = LinkObservation {
                        client_latency_ms: latest.get(latest.len() / 2).copied().unwrap_or(0.0),
                        client_idle: latest.is_empty(),
                        ..Default::default()
                    };
                    self.controller.observe(now, observation);
                }
                self.rates
                    .push((self.now_us, self.controller.bitrate_bps()));
                if !self.controller.holds_frames(self.now_us) {
                    self.send();
                }
                self.now_us += TICK_US;
            }
            self
        }

        fn send(&mut self) {
            // A keyframe first, then small ones.
            let share = u64::from(self.controller.bitrate_bps()) / 8 / 60;
            let bytes = if self.sequence == 0 { share * 5 } else { share };
            self.sequence += 1;
            self.controller.sent(self.sequence, bytes, self.now_us);
            // The link carries a millisecond's worth at a time.
            let mut at = self.free_us.max(self.now_us);
            let mut left = bytes * 8;
            while left > 0 {
                left = left.saturating_sub((self.carries)(at) / 1000);
                at += 1000;
            }
            self.free_us = at;
            let last = self
                .shown
                .last()
                .map_or(0, |last| last.sent_us + last.delay_us);
            let arrived = (at + (self.way_us)(self.now_us)).max(last);
            let last = self.acks.back().map_or(0, |(at, _)| *at);
            let acknowledged = (arrived + (self.back_us)(self.now_us)).max(last);
            self.acks.push_back((acknowledged, self.sequence));
            self.shown.push(Shown {
                sent_us: self.now_us,
                delay_us: arrived - self.now_us,
            });
            self.latencies_ms
                .push((acknowledged, (arrived - self.now_us) as f32 / 1000.0));
        }

        /// The delays of the pictures sent from `from_s` to `to_s` seconds in, lowest first.
        fn delays_ms(&self, from_s: u64, to_s: u64) -> Vec<u64> {
            let within = (from_s + 1) * 1_000_000..(to_s + 1) * 1_000_000;
            let mut delays: Vec<u64> = self
                .shown
                .iter()
                .filter(|shown| within.contains(&shown.sent_us))
                .map(|shown| shown.delay_us / 1000)
                .collect();
            delays.sort_unstable();
            delays
        }

        fn mean_rate(&self, from_s: u64, to_s: u64) -> u64 {
            let within = (from_s + 1) * 1_000_000..(to_s + 1) * 1_000_000;
            let rates = self.rates.iter().filter(|(at, _)| within.contains(at));
            let rates: Vec<u64> = rates.map(|(_, rate)| u64::from(*rate)).collect();
            rates.iter().sum::<u64>() / rates.len() as u64
        }

        fn lowest_rate(&self, from_s: u64, to_s: u64) -> u32 {
            let within = (from_s + 1) * 1_000_000..(to_s + 1) * 1_000_000;
            let rates = self.rates.iter().filter(|(at, _)| within.contains(at));
            rates.map(|(_, rate)| *rate).min().unwrap()
        }
    }

    fn median(sorted: &[u64]) -> u64 {
        sorted[sorted.len() / 2]
    }

    #[test]
    fn pictures_stay_near_the_links_own_delay_from_the_start() {
        for (megabits, most) in [(1, 1200), (2, 900), (5, 700), (20, 400)] {
            let mut link = Link::megabits(megabits);
            link.run(30);
            let all = link.delays_ms(0, 30);
            assert!(all[all.len() - 1] <= most, "{megabits} Mb/s: {all:?}");
            let settled = link.delays_ms(4, 30);
            assert!(median(&settled) <= 350, "{megabits}: {}", median(&settled));
            // The link is used: at least two thirds of it on average.
            let mean = link.mean_rate(4, 30);
            assert!(mean * 3 >= megabits * 2_000_000, "{megabits}: {mean}");
        }
    }

    #[test]
    fn a_link_with_room_gets_every_picture_and_the_rate_only_rises() {
        for (megabits, way_us) in [(200, 100_000), (1000, 500)] {
            let mut link = Link::new(move |_| megabits * 1_000_000, move |_| way_us, true);
            let start = link.controller.bitrate_bps();
            link.run(20);
            assert_eq!(link.lowest_rate(0, 20), start);
            assert_eq!(link.controller.bitrate_bps(), 80_000_000);
            assert_eq!(link.delays_ms(1, 11).len(), 10 * 60, "{megabits} Mb/s");
        }
    }

    #[test]
    fn a_link_that_drops_from_twenty_to_one_is_followed_at_once() {
        let carries = |at| {
            if at < 11_000_000 {
                20_000_000
            } else {
                1_000_000
            }
        };
        let mut link = Link::new(carries, |_| 100_000, true);
        link.run(30);
        assert!(link.lowest_rate(0, 10) >= 10_000_000);
        // What was on its way when the link dropped comes late; nothing is added to it.
        let after = link.delays_ms(20, 30);
        assert!(median(&after) <= 300, "{}", median(&after));
        assert!(link.lowest_rate(12, 30) <= 1_000_000);
    }

    #[test]
    fn a_link_that_stops_for_three_seconds_keeps_its_rate() {
        let carries = |at| {
            if (11_000_000..14_000_000).contains(&at) {
                0
            } else {
                100_000_000
            }
        };
        let mut link = Link::new(carries, |_| 20_000, true);
        link.run(10);
        let before = link.controller.bitrate_bps();
        link.run(6);
        assert!(link.lowest_rate(10, 16) >= before);
        // No picture is sent into the stall once it shows, and all of them right after it.
        assert_eq!(link.delays_ms(11, 13).len(), 0);
        assert_eq!(link.delays_ms(14, 16).len(), 120);
    }

    #[test]
    fn uneven_delays_are_no_full_link() {
        // Every tenth of a second takes another way, up to 160 ms longer.
        let way = |at: u64| 50_000 + (at / 100_000 * 7919 % 9) * 20_000;
        let mut link = Link::new(|_| 100_000_000, way, true);
        let start = link.controller.bitrate_bps();
        link.run(30);
        assert!(link.lowest_rate(0, 30) >= start * 9 / 16);
    }

    /// 40 ms and up to 400 more, another time for every picture.
    fn uneven(at: u64) -> u64 {
        40_000 + (at / TICK_US).wrapping_mul(0x9E37_79B9_7F4A_7C15) % 400_000
    }

    #[test]
    fn a_very_uneven_link_with_room_gets_its_pictures_and_its_rate_back() {
        let mut both_ways = Link::new(|_| 20_000_000, uneven, true);
        let mut only_back = Link::new(|_| 20_000_000, |_| 30_000, true);
        only_back.back_us = Box::new(uneven);
        for (name, link) in [("both ways", &mut both_ways), ("only back", &mut only_back)] {
            link.run(40);
            let pictures = link.delays_ms(5, 40).len();
            assert!(pictures >= 35 * 57, "{name}: {pictures}");
            let mean = link.mean_rate(5, 40);
            assert!(mean >= 5_000_000, "{name}: {mean}");
        }
    }

    #[test]
    fn a_slow_link_that_is_uneven_too_is_still_followed() {
        let way = |at| 60_000 + uneven(at) / 4;
        let mut link = Link::new(|_| 1_000_000, way, true);
        link.run(40);
        let settled = link.delays_ms(5, 40);
        assert!(median(&settled) <= 400, "{}", median(&settled));
        assert!(settled[settled.len() - 1] <= 1200, "{settled:?}");
        assert!(link.mean_rate(5, 40) >= 600_000);
    }

    #[test]
    fn a_way_that_has_become_longer_is_no_full_link_for_long() {
        let way = |at| if at < 6_000_000 { 20_000 } else { 200_000 };
        let mut link = Link::new(|_| 100_000_000, way, true);
        link.run(30);
        assert!(link.lowest_rate(6, 30) >= 4_000_000);
        assert!(link.controller.bitrate_bps() >= 15_000_000);
    }

    #[test]
    fn a_client_that_acknowledges_nothing_is_held_back_by_nothing() {
        let mut link = Link::new(|_| 1_000_000, |_| 100_000, false);
        link.run(3);
        assert!(link.delays_ms(0, 3).len() >= 180);
    }

    #[test]
    fn acknowledgements_of_unknown_or_old_frames_change_nothing() {
        let mut flight = Flight::new();
        assert_eq!(flight.acknowledged(3, 1_000_000, 1_000), None);
        flight.sent(1, 100_000, 1_000);
        assert!(flight.is_full(1_000));
        assert_eq!(flight.acknowledged(9, 1_000_000, 2_000), None);
        assert!(flight.is_full(2_000));
        flight.acknowledged(1, 1_000_000, 3_000);
        assert!(!flight.is_full(3_000));
        flight.acknowledged(1, 1_000_000, 4_000);
        assert_eq!(flight.on_the_way, 0);
    }
}
