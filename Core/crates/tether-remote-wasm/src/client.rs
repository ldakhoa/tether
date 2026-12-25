//! The browser client's session logic, without JavaScript: the protocol connection plus the
//! bookkeeping the Swift client keeps around it (`SessionCore` and `RemoteStream` in
//! `Packages/TetherRemote/Sources/TetherRemoteClient`), so both clients tell the host the same
//! things at the same moments.
//!
//! - **Clock.** [`WebClient::ping`] remembers when each ping left; a matching pong goes into a
//!   [`ClockSync`], which turns the host's capture times into this clock for latency figures.
//! - **Streams.** A stream is tracked from its `StreamStarted` reply to `StreamEnded` or the
//!   page's own `StopStream`. Frames are counted as they arrive, and the page reports each frame
//!   it shows ([`WebClient::frame_displayed`]), has to drop ([`WebClient::frame_dropped`]) or
//!   passes over for a newer one when the display refreshes ([`WebClient::frame_skipped`]);
//!   [`WebClient::send_feedback`] turns that into the once-a-second `Feedback` message.

use std::collections::{HashMap, VecDeque};

use tether_remote::connection::{ClientConfig, PairedHost};
use tether_remote::latency::{ClockSync, FrameStats, FrameStatsSnapshot};
use tether_remote::{
    ClientConnection, ClientEvent, ClientMessage, HostMessage, KeyPair, ProtocolError, ReplyResult,
    StreamFeedback, VersionRange, VideoCodec,
};

/// Pings waiting for their pong; older ones are forgotten (as in the Swift client).
const MAX_PENDING_PINGS: usize = 16;

/// The client's long-term identity, as the page stores it.
#[derive(Debug, Clone)]
pub struct Identity {
    pub client_id: String,
    /// Shown on the Mac in the paired devices list.
    pub client_name: String,
    pub keys: KeyPair,
}

impl Identity {
    fn config(self) -> ClientConfig {
        ClientConfig {
            client_id: self.client_id,
            client_name: self.client_name,
            identity: self.keys,
            versions: VersionRange::CURRENT,
        }
    }
}

pub struct WebClient {
    connection: ClientConnection,
    clock: ClockSync,
    /// (nonce, client time it was sent at).
    pings: VecDeque<(u64, u64)>,
    next_nonce: u64,
    streams: HashMap<u32, StreamTracker>,
}

impl WebClient {
    /// Starts pairing with the code the Mac shows.
    pub fn pair(identity: Identity, code: &str) -> Result<Self, ProtocolError> {
        Ok(Self::new(ClientConnection::pair(identity.config(), code)?))
    }

    /// Reconnects to a Mac paired earlier.
    pub fn connect(identity: Identity, host: PairedHost) -> Result<Self, ProtocolError> {
        Ok(Self::new(ClientConnection::connect(
            identity.config(),
            host,
        )?))
    }

    fn new(connection: ClientConnection) -> Self {
        WebClient {
            connection,
            clock: ClockSync::default(),
            pings: VecDeque::new(),
            next_nonce: 1,
            streams: HashMap::new(),
        }
    }

    pub fn is_established(&self) -> bool {
        self.connection.is_established()
    }

    pub fn is_closed(&self) -> bool {
        self.connection.is_closed()
    }

    /// Bytes to write to the socket: the hello right after creation, then handshake messages
    /// and sealed messages.
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        self.connection.take_outgoing()
    }

    /// Feeds bytes from the socket, in any chunking, and returns what they completed.
    /// `now_us` is the client clock, for pongs. On error the connection is over.
    pub fn receive(
        &mut self,
        bytes: &[u8],
        now_us: u64,
    ) -> Result<Vec<ClientEvent>, ProtocolError> {
        let events = self.connection.receive(bytes)?;
        for event in &events {
            if let ClientEvent::Message(message) = event {
                self.observe(message, now_us);
            }
        }
        Ok(events)
    }

    fn observe(&mut self, message: &HostMessage, now_us: u64) {
        match message {
            HostMessage::Reply {
                result: ReplyResult::StreamStarted(info),
                ..
            } => {
                // Registered when the reply arrives: frames may follow at once.
                self.streams.insert(
                    info.stream_id,
                    StreamTracker {
                        independent_frames: info.codec == VideoCodec::Mjpeg,
                        ..StreamTracker::default()
                    },
                );
            }
            HostMessage::StreamFormat(info) => {
                if let Some(stream) = self.streams.get_mut(&info.stream_id) {
                    stream.independent_frames = info.codec == VideoCodec::Mjpeg;
                }
            }
            HostMessage::VideoFrame(frame) => {
                if let Some(stream) = self.streams.get_mut(&frame.stream_id) {
                    stream.received(frame.data.len(), frame.keyframe);
                }
            }
            HostMessage::StreamEnded { stream_id, .. } => {
                self.streams.remove(stream_id);
            }
            HostMessage::Pong {
                nonce,
                client_time_us,
                host_time_us,
            } => {
                let Some(index) = self.pings.iter().position(|(n, _)| n == nonce) else {
                    return;
                };
                let (_, sent) = self.pings.remove(index).unwrap_or_default();
                if sent == *client_time_us {
                    self.clock.record(sent, *host_time_us, now_us);
                }
            }
            _ => {}
        }
    }

    /// Seals a message for the host. A `StopStream` also stops tracking the stream.
    pub fn send(&mut self, message: &ClientMessage) -> Result<(), ProtocolError> {
        if let ClientMessage::StopStream { stream_id } = message {
            self.streams.remove(stream_id);
        }
        self.connection.send(message)
    }

    /// Sends a ping for the clock estimate. Does nothing before the session is up.
    pub fn ping(&mut self, now_us: u64) -> Result<(), ProtocolError> {
        if !self.is_established() {
            return Ok(());
        }
        let nonce = self.next_nonce;
        self.next_nonce += 1;
        if self.pings.len() == MAX_PENDING_PINGS {
            self.pings.pop_front();
        }
        self.pings.push_back((nonce, now_us));
        self.connection.send(&ClientMessage::Ping {
            nonce,
            client_time_us: now_us,
        })
    }

    /// Sends each tracked stream's `Feedback` for the interval since the last call, then starts
    /// a new interval. Call once a second.
    pub fn send_feedback(&mut self) -> Result<(), ProtocolError> {
        if !self.is_established() {
            return Ok(());
        }
        let mut ids: Vec<u32> = self.streams.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            if let Some(feedback) = self.streams.get_mut(&id).map(|s| s.feedback(id)) {
                self.connection.send(&ClientMessage::Feedback(feedback))?;
            }
        }
        Ok(())
    }

    /// The page showed a frame. `capture_time_us` is the frame's host timestamp.
    pub fn frame_displayed(
        &mut self,
        stream_id: u32,
        capture_time_us: u64,
        size_bytes: usize,
        now_us: u64,
    ) {
        let latency = self
            .clock
            .to_client_time(capture_time_us)
            .map(|captured| now_us.saturating_sub(captured));
        if let Some(stream) = self.streams.get_mut(&stream_id) {
            stream.displayed(now_us, latency, size_bytes);
        }
    }

    /// The page could not show a frame. Asks the host for a keyframe, once until one arrives;
    /// returns whether it asked.
    pub fn frame_dropped(
        &mut self,
        stream_id: u32,
        size_bytes: usize,
    ) -> Result<bool, ProtocolError> {
        let ask = self
            .streams
            .get_mut(&stream_id)
            .is_some_and(|stream| stream.dropped(size_bytes));
        if ask {
            self.connection
                .send(&ClientMessage::RequestKeyframe { stream_id })?;
        }
        Ok(ask)
    }

    /// The page threw away frames it had already handed to its decoder (resetting the decoder to
    /// start again from a keyframe, or after a decoder error), `size_bytes` in all. They count
    /// as dropped and leave the backlog, but ask for no keyframe: the page is either decoding
    /// one already or reports the error with `frame_dropped`.
    pub fn frames_discarded(&mut self, stream_id: u32, count: u32, size_bytes: usize) {
        if let Some(stream) = self.streams.get_mut(&stream_id) {
            stream.discarded(count, size_bytes);
        }
    }

    /// The page decoded a frame and passed over it for a newer one at the display's refresh
    /// (the stream outpaced the display, or the page caught up after a pause). It leaves the
    /// backlog but says nothing about the link: it is not a drop and asks for no keyframe.
    pub fn frame_skipped(&mut self, stream_id: u32, size_bytes: usize) {
        if let Some(stream) = self.streams.get_mut(&stream_id) {
            stream.skipped(size_bytes);
        }
    }

    /// Frames a second, latency and bitrate of a stream over the last second.
    pub fn statistics(&mut self, stream_id: u32, now_us: u64) -> Option<FrameStatsSnapshot> {
        self.streams
            .get_mut(&stream_id)
            .map(|stream| stream.stats.snapshot(now_us))
    }

    /// The last measured round trip to the host.
    pub fn round_trip_us(&self) -> Option<u64> {
        self.clock.round_trip_us()
    }

    /// A host timestamp in this client's clock, once a pong has been measured.
    pub fn to_client_time(&self, host_us: u64) -> Option<u64> {
        self.clock.to_client_time(host_us)
    }
}

/// One stream's counters between two feedback messages. Same rules as `RemoteStream`.
#[derive(Debug, Default)]
pub struct StreamTracker {
    received: u32,
    dropped: u32,
    backlog_bytes: usize,
    latencies_ms: Vec<f32>,
    awaiting_keyframe: bool,
    independent_frames: bool,
    stats: FrameStats,
}

impl StreamTracker {
    fn received(&mut self, size_bytes: usize, keyframe: bool) {
        self.received = self.received.saturating_add(1);
        self.backlog_bytes += size_bytes;
        if keyframe {
            self.awaiting_keyframe = false;
        }
    }

    fn displayed(&mut self, now_us: u64, latency_us: Option<u64>, size_bytes: usize) {
        self.stats
            .record_frame(now_us, latency_us, size_bytes as u64);
        self.backlog_bytes = self.backlog_bytes.saturating_sub(size_bytes);
        if let Some(latency) = latency_us {
            self.latencies_ms.push(latency as f32 / 1000.0);
        }
    }

    /// True when this drop should ask for a keyframe.
    fn dropped(&mut self, size_bytes: usize) -> bool {
        self.dropped = self.dropped.saturating_add(1);
        self.backlog_bytes = self.backlog_bytes.saturating_sub(size_bytes);
        let ask = !self.independent_frames && !self.awaiting_keyframe;
        self.awaiting_keyframe = true;
        ask
    }

    fn skipped(&mut self, size_bytes: usize) {
        self.backlog_bytes = self.backlog_bytes.saturating_sub(size_bytes);
    }

    fn discarded(&mut self, count: u32, size_bytes: usize) {
        self.dropped = self.dropped.saturating_add(count);
        self.backlog_bytes = self.backlog_bytes.saturating_sub(size_bytes);
    }

    fn feedback(&mut self, stream_id: u32) -> StreamFeedback {
        self.latencies_ms.sort_by(f32::total_cmp);
        let median = self
            .latencies_ms
            .get(self.latencies_ms.len() / 2)
            .copied()
            .unwrap_or(0.0);
        let feedback = StreamFeedback {
            stream_id,
            frames_received: self.received,
            frames_dropped: self.dropped,
            latency_ms: median,
            backlog_bytes: u32::try_from(self.backlog_bytes).unwrap_or(u32::MAX),
        };
        self.received = 0;
        self.dropped = 0;
        self.latencies_ms.clear();
        feedback
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use tether_remote::connection::{HostConfig, TrustedClient};
    use tether_remote::{
        HostConnection, HostEvent, PairingGate, StreamInfo, VideoFrame, generate_keypair,
    };

    /// The wrapper's client and a real host connection, joined back to back.
    struct Link {
        client: WebClient,
        host: HostConnection,
        client_events: Vec<ClientEvent>,
        host_events: Vec<HostEvent>,
        /// The client's clock.
        now_us: u64,
    }

    impl Link {
        fn new(client: WebClient, host: HostConnection) -> Self {
            Link {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
                now_us: 1_000_000,
            }
        }

        /// Moves bytes both ways, a few at a time as a WebSocket might, until both are quiet.
        fn pump(&mut self) {
            loop {
                let to_host = self.client.take_outgoing();
                let to_client = self.host.take_outgoing();
                if to_host.is_empty() && to_client.is_empty() {
                    return;
                }
                if !to_host.is_empty() && !self.host.is_closed() {
                    self.host_events
                        .extend(self.host.receive(&to_host).unwrap());
                }
                for chunk in to_client.chunks(1000) {
                    if self.client.is_closed() {
                        break;
                    }
                    let events = self.client.receive(chunk, self.now_us).unwrap();
                    self.client_events.extend(events);
                }
            }
        }

        fn host_messages(&self) -> Vec<ClientMessage> {
            self.host_events
                .iter()
                .filter_map(|event| match event {
                    HostEvent::Message(message) => Some(message.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    fn identity(keys: &KeyPair) -> Identity {
        Identity {
            client_id: "client-1".into(),
            client_name: "A browser on this Mac".into(),
            keys: keys.clone(),
        }
    }

    fn host_config(keys: &KeyPair) -> HostConfig {
        HostConfig {
            host_id: "host-1".into(),
            host_name: "Test Mac".into(),
            identity: keys.clone(),
            versions: VersionRange::CURRENT,
        }
    }

    /// Pairs once and returns what each side stored.
    fn pair() -> (KeyPair, KeyPair, PairedHost, TrustedClient) {
        let host_keys = generate_keypair();
        let client_keys = generate_keypair();
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let client = WebClient::pair(identity(&client_keys), &code).unwrap();
        let host = HostConnection::new(host_config(&host_keys), vec![], gate).unwrap();
        let mut link = Link::new(client, host);
        link.pump();
        assert!(link.client.is_established() && link.host.is_established());
        let paired = link
            .client_events
            .iter()
            .find_map(|event| match event {
                ClientEvent::Paired(host) => Some(host.clone()),
                _ => None,
            })
            .unwrap();
        let trusted = link
            .host_events
            .iter()
            .find_map(|event| match event {
                HostEvent::ClientPaired(client) => Some(client.clone()),
                _ => None,
            })
            .unwrap();
        (host_keys, client_keys, paired, trusted)
    }

    fn reconnected() -> Link {
        let (host_keys, client_keys, paired, trusted) = pair();
        let client = WebClient::connect(identity(&client_keys), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_keys),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut link = Link::new(client, host);
        link.pump();
        assert!(link.client.is_established() && link.host.is_established());
        link
    }

    fn stream_info(stream_id: u32) -> StreamInfo {
        StreamInfo {
            stream_id,
            device_id: "D".into(),
            codec: tether_remote::VideoCodec::H264,
            width: 600,
            height: 1200,
            point_width: 300.0,
            point_height: 600.0,
            orientation: tether_remote::Orientation::Portrait,
            capabilities: Default::default(),
        }
    }

    fn frame(stream_id: u32, sequence: u64, keyframe: bool, capture_time_us: u64) -> HostMessage {
        HostMessage::VideoFrame(VideoFrame {
            stream_id,
            sequence,
            capture_time_us,
            keyframe,
            parameter_sets: if keyframe {
                vec![vec![0x67, 0x64, 0, 0x1F], vec![0x68, 1]]
            } else {
                vec![]
            },
            data: vec![0xAB; 3000],
        })
    }

    #[test]
    fn pairs_with_a_code_and_stores_the_host_key() {
        let (host_keys, client_keys, paired, trusted) = pair();
        assert_eq!(paired.host_id, "host-1");
        assert_eq!(paired.host_name, "Test Mac");
        assert_eq!(paired.host_public_key, host_keys.public_key);
        assert_eq!(trusted.client_name, "A browser on this Mac");
        assert_eq!(trusted.public_key, client_keys.public_key);
    }

    #[test]
    fn a_wrong_code_is_refused() {
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let wrong = if code == "000000" { "111111" } else { "000000" };
        let client = WebClient::pair(identity(&generate_keypair()), wrong).unwrap();
        let host = HostConnection::new(host_config(&generate_keypair()), vec![], gate).unwrap();
        let mut link = Link::new(client, host);
        link.pump();
        assert!(link.client.is_closed());
        assert!(
            link.client_events
                .contains(&ClientEvent::Rejected(tether_remote::Rejection::WrongCode))
        );
    }

    #[test]
    fn reconnects_and_carries_messages_both_ways() {
        let mut link = reconnected();
        assert!(
            !link
                .client_events
                .iter()
                .any(|event| matches!(event, ClientEvent::Paired(_)))
        );

        link.client.send(&ClientMessage::SubscribeDevices).unwrap();
        link.host
            .send(HostMessage::Devices { devices: vec![] })
            .unwrap();
        link.pump();
        assert_eq!(link.host_messages(), vec![ClientMessage::SubscribeDevices]);
        assert_eq!(
            link.client_events.last(),
            Some(&ClientEvent::Message(HostMessage::Devices {
                devices: vec![]
            }))
        );
    }

    #[test]
    fn a_forgotten_client_is_told_it_is_not_paired() {
        let (host_keys, client_keys, paired, _) = pair();
        let client = WebClient::connect(identity(&client_keys), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_keys),
            vec![],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut link = Link::new(client, host);
        link.pump();
        assert!(
            link.client_events
                .contains(&ClientEvent::Rejected(tether_remote::Rejection::NotPaired))
        );
    }

    #[test]
    fn pongs_set_the_clock() {
        let mut link = reconnected();
        link.client.ping(link.now_us).unwrap();
        link.pump();
        let Some(ClientMessage::Ping {
            nonce,
            client_time_us,
        }) = link.host_messages().last().cloned()
        else {
            panic!("no ping");
        };
        // The host's clock is 5 s ahead; the answer takes 2 ms to come back.
        link.host
            .send(HostMessage::Pong {
                nonce,
                client_time_us,
                host_time_us: client_time_us + 5_001_000,
            })
            .unwrap();
        link.now_us += 2_000;
        link.pump();
        assert_eq!(link.client.round_trip_us(), Some(2_000));
        assert_eq!(link.client.to_client_time(7_000_000), Some(2_000_000));

        // A pong nobody asked for changes nothing.
        link.host
            .send(HostMessage::Pong {
                nonce: 99,
                client_time_us: 5,
                host_time_us: 50,
            })
            .unwrap();
        link.pump();
        assert_eq!(link.client.round_trip_us(), Some(2_000));
    }

    #[test]
    fn feedback_follows_the_swift_client() {
        let mut link = reconnected();
        // Clock: host = client + 5 s, measured with a 2 ms round trip.
        link.client.ping(link.now_us).unwrap();
        link.pump();
        let Some(ClientMessage::Ping {
            nonce,
            client_time_us,
        }) = link.host_messages().last().cloned()
        else {
            panic!("no ping");
        };
        link.host
            .send(HostMessage::Pong {
                nonce,
                client_time_us,
                host_time_us: client_time_us + 5_001_000,
            })
            .unwrap();
        link.now_us += 2_000;
        link.pump();

        link.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(stream_info(7)),
            })
            .unwrap();
        let capture = link.now_us + 5_000_000;
        for (sequence, keyframe) in [(0, true), (1, false), (2, false)] {
            link.host
                .send(frame(7, sequence, keyframe, capture))
                .unwrap();
        }
        // Frames of a stream nobody started are not counted.
        link.host.send(frame(8, 0, true, capture)).unwrap();
        link.pump();

        // Two shown 30 ms after capture, one dropped: that asks for a keyframe once.
        link.client
            .frame_displayed(7, capture, 3000, link.now_us + 30_000);
        link.client
            .frame_displayed(7, capture, 3000, link.now_us + 30_000);
        assert!(link.client.frame_dropped(7, 3000).unwrap());
        assert!(!link.client.frame_dropped(7, 0).unwrap());
        link.client.send_feedback().unwrap();
        link.pump();
        let messages = link.host_messages();
        assert!(messages.contains(&ClientMessage::RequestKeyframe { stream_id: 7 }));
        assert_eq!(
            messages.last(),
            Some(&ClientMessage::Feedback(StreamFeedback {
                stream_id: 7,
                frames_received: 3,
                frames_dropped: 2,
                latency_ms: 30.0,
                backlog_bytes: 0,
            }))
        );
        let stats = link.client.statistics(7, link.now_us + 30_000).unwrap();
        assert_eq!(stats.fps, 2.0);
        assert_eq!(stats.latency_median_ms, Some(30.0));

        // A new interval starts from zero; a keyframe allows the next keyframe request.
        link.host.send(frame(7, 3, true, capture)).unwrap();
        link.pump();
        assert!(link.client.frame_dropped(7, 3000).unwrap());
        link.client.send_feedback().unwrap();
        link.pump();
        assert!(matches!(
            link.host_messages().last(),
            Some(ClientMessage::Feedback(StreamFeedback {
                frames_received: 1,
                frames_dropped: 1,
                latency_ms: 0.0,
                ..
            }))
        ));

        // Stopping the stream ends its feedback.
        link.client
            .send(&ClientMessage::StopStream { stream_id: 7 })
            .unwrap();
        let before = link.host_messages().len();
        link.client.send_feedback().unwrap();
        link.pump();
        assert_eq!(link.host_messages().len(), before + 1);
        assert!(link.client.statistics(7, link.now_us).is_none());
    }

    #[test]
    fn jpeg_drops_leave_the_backlog_without_requesting_another_keyframe() {
        let mut link = reconnected();
        let mut info = stream_info(7);
        link.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(info.clone()),
            })
            .unwrap();
        info.codec = VideoCodec::Mjpeg;
        link.host.send(HostMessage::StreamFormat(info)).unwrap();
        link.host
            .send(HostMessage::VideoFrame(VideoFrame {
                stream_id: 7,
                sequence: 1,
                capture_time_us: 1_000_000,
                keyframe: true,
                parameter_sets: vec![],
                data: vec![0xff, 0xd8, 0xff, 0xd9],
            }))
            .unwrap();
        link.pump();
        assert!(!link.client.frame_dropped(7, 4).unwrap());
        link.client.send_feedback().unwrap();
        link.pump();
        assert_eq!(
            link.host_messages(),
            vec![
                ClientMessage::VideoAck {
                    stream_id: 7,
                    sequence: 1,
                },
                ClientMessage::Feedback(StreamFeedback {
                    stream_id: 7,
                    frames_received: 1,
                    frames_dropped: 1,
                    latency_ms: 0.0,
                    backlog_bytes: 0,
                })
            ]
        );
    }

    #[test]
    fn discarded_frames_leave_the_backlog_without_asking_for_a_keyframe() {
        let mut link = reconnected();
        link.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(stream_info(4)),
            })
            .unwrap();
        for (sequence, keyframe) in [(0, true), (1, false), (2, false)] {
            link.host.send(frame(4, sequence, keyframe, 10)).unwrap();
        }
        link.pump();
        // The keyframe is shown; the decoder is reset with the other two still in it.
        link.client.frame_displayed(4, 10, 3000, link.now_us);
        link.client.frames_discarded(4, 2, 6000);
        link.client.send_feedback().unwrap();
        link.pump();
        let messages = link.host_messages();
        assert!(!messages.contains(&ClientMessage::RequestKeyframe { stream_id: 4 }));
        assert!(matches!(
            messages.last(),
            Some(ClientMessage::Feedback(StreamFeedback {
                frames_received: 3,
                frames_dropped: 2,
                backlog_bytes: 0,
                ..
            }))
        ));
        // A stream nobody started is ignored.
        link.client.frames_discarded(9, 1, 100);
    }

    #[test]
    fn skipped_frames_leave_the_backlog_without_counting_as_dropped() {
        let mut link = reconnected();
        link.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(stream_info(4)),
            })
            .unwrap();
        for (sequence, keyframe) in [(0, true), (1, false), (2, false)] {
            link.host.send(frame(4, sequence, keyframe, 10)).unwrap();
        }
        link.pump();
        // Two frames are passed over at a refresh for the newest, which is shown.
        link.client.frame_skipped(4, 3000);
        link.client.frame_skipped(4, 3000);
        link.client.frame_displayed(4, 10, 3000, link.now_us);
        link.client.send_feedback().unwrap();
        link.pump();
        let messages = link.host_messages();
        assert!(!messages.contains(&ClientMessage::RequestKeyframe { stream_id: 4 }));
        assert!(matches!(
            messages.last(),
            Some(ClientMessage::Feedback(StreamFeedback {
                frames_received: 3,
                frames_dropped: 0,
                backlog_bytes: 0,
                ..
            }))
        ));
        // Only the shown frame counts towards the frame rate.
        let stats = link.client.statistics(4, link.now_us).unwrap();
        assert!(stats.fps <= 1.0 + f64::EPSILON);
        // A stream nobody started is ignored.
        link.client.frame_skipped(9, 100);
    }

    #[test]
    fn a_stream_ended_by_the_host_is_forgotten() {
        let mut link = reconnected();
        link.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(stream_info(3)),
            })
            .unwrap();
        link.host
            .send(HostMessage::StreamEnded {
                stream_id: 3,
                reason: "The device shut down.".into(),
            })
            .unwrap();
        link.pump();
        assert!(link.client.statistics(3, link.now_us).is_none());
    }

    #[test]
    fn nothing_is_sent_before_the_session_is_up() {
        let mut client = WebClient::pair(identity(&generate_keypair()), "123456").unwrap();
        let hello = client.take_outgoing();
        assert!(!hello.is_empty());
        client.ping(1).unwrap();
        client.send_feedback().unwrap();
        assert!(client.take_outgoing().is_empty());
        assert!(matches!(
            client.send(&ClientMessage::SubscribeDevices),
            Err(ProtocolError::NotEstablished)
        ));
    }
}
