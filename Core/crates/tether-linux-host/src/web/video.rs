//! Stream the SDK emulator's JPEG frames. All coordinates refer to the native screen.
use std::{sync::Arc, time::Instant};
use tether_android_host::{
    AndroidHost,
    pictures::{self, Shape, Sink},
};
use tether_core::{model, orientation::DeviceOrientation};
use tether_remote::*;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

pub enum Event {
    Format(u32, Shape),
    Turn(u32, Orientation),
    Frame(VideoFrame),
    End(u32),
}

struct Output {
    stream: u32,
    start: Instant,
    sequence: std::sync::atomic::AtomicU64,
    send: mpsc::Sender<Event>,
    stop: CancellationToken,
    ended: CancellationToken,
}

fn orientation(turn: DeviceOrientation) -> Orientation {
    match turn {
        DeviceOrientation::Portrait => Orientation::Portrait,
        DeviceOrientation::LandscapeLeft => Orientation::LandscapeLeft,
        DeviceOrientation::PortraitUpsideDown => Orientation::PortraitUpsideDown,
        DeviceOrientation::LandscapeRight => Orientation::LandscapeRight,
    }
}

impl Output {
    fn required(&self, event: Event) {
        if self.send.try_send(event).is_err() {
            self.stop.cancel();
        }
    }
}
impl Sink for Output {
    fn shape(&self, shape: Shape) {
        self.required(Event::Format(self.stream, shape));
    }
    fn turned(&self, turn: DeviceOrientation) {
        self.required(Event::Turn(self.stream, orientation(turn)));
    }
    fn end(&self) {
        self.ended.cancel();
        self.required(Event::End(self.stream));
    }
    fn picture(&self, _: bool, _: u64, data: &[u8]) {
        let Ok(permit) = self.send.try_reserve() else {
            return;
        };
        permit.send(Event::Frame(VideoFrame {
            stream_id: self.stream,
            sequence: self
                .sequence
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            capture_time_us: self.start.elapsed().as_micros() as u64,
            keyframe: true,
            parameter_sets: vec![],
            data: data.to_owned(),
        }));
    }
}

/// Only the continuous emulator session that produced a screen authorizes
/// an upload. A resize needs new geometry for gestures, even on that session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    pub id: String,
    pub registration: String,
}

pub struct Screen {
    pub recipient: Recipient,
    ready: bool,
    formatted: watch::Sender<bool>,
    ended: CancellationToken,
}

impl Screen {
    pub fn new(id: String, registration: String, ended: CancellationToken) -> Self {
        Self {
            recipient: Recipient { id, registration },
            ready: false,
            formatted: watch::channel(false).0,
            ended,
        }
    }

    pub fn resize_from(&mut self, previous: &Self) -> bool {
        if self.recipient != previous.recipient || previous.ended.is_cancelled() {
            return false;
        }
        self.ready = previous.ready;
        self.formatted = previous.formatted.clone();
        self.formatted.send_replace(false);
        true
    }

    pub fn started(&mut self) {
        self.ready = true;
        if !self.ended.is_cancelled() {
            self.formatted.send_replace(true);
        }
    }

    /// A flow can wait for a resize of a previously authorized screen. Closing
    /// or replacing the last matching mirror drops the sender and refuses it.
    pub fn format_ready(&self) -> watch::Receiver<bool> {
        self.formatted.subscribe()
    }

    pub fn authorized(&self, registration: &str) -> Option<&Recipient> {
        (self.ready
            && !self.ended.is_cancelled()
            && !registration.is_empty()
            && self.recipient.registration == registration)
            .then_some(&self.recipient)
    }
}

pub struct Mirror {
    pub screen: Screen,
    pub pending: Option<u32>,
    pub shape: Option<Shape>,
    pub stream: pictures::Stream,
}

impl Mirror {
    pub async fn open(
        host: &AndroidHost,
        request: StreamRequest,
        request_id: u32,
        stream: u32,
        send: mpsc::Sender<Event>,
        stop: CancellationToken,
        start: Instant,
    ) -> Option<Self> {
        if !request.codecs.contains(&VideoCodec::Mjpeg) {
            return None;
        }
        let id = request.device_id;
        let session = host.session_now(&id).ok()?;
        let ended = stop.child_token();
        let screen = Screen::new(id, session.registration().to_owned(), ended.clone());
        let output = Output {
            ended,
            stream,
            send,
            stop,
            start,
            sequence: 0.into(),
        };
        let stream = pictures::open(
            session,
            pictures::Kind::Jpeg {
                fps: request.max_fps.clamp(1, 20),
            },
            Arc::new(output),
        )
        .await
        .ok()?;
        Some(Self {
            screen,
            pending: Some(request_id),
            shape: None,
            stream,
        })
    }

    pub fn format(&mut self, stream_id: u32, shape: Shape) -> HostMessage {
        self.screen.started();
        self.shape = Some(shape);
        let info = StreamInfo {
            stream_id,
            device_id: self.screen.recipient.id.clone(),
            codec: VideoCodec::Mjpeg,
            width: shape.width,
            height: shape.height,
            point_width: shape.point_width as f32,
            point_height: shape.point_height as f32,
            orientation: orientation(shape.orientation),
            capabilities: DeviceCapabilities {
                touch: true,
                multi_touch: true,
                buttons: true,
                ..Default::default()
            },
        };
        if let Some(request_id) = self.pending.take() {
            HostMessage::Reply {
                request_id,
                result: ReplyResult::StreamStarted(info),
            }
        } else {
            HostMessage::StreamFormat(info)
        }
    }
}

pub fn points(shape: Shape, touches: &[TouchPoint]) -> Option<Vec<model::TouchPoint>> {
    if touches.is_empty() || touches.len() > 10 {
        return None;
    }
    touches
        .iter()
        .map(|t| {
            if t.finger >= 10 || !(0.0..=1.0).contains(&t.x) || !(0.0..=1.0).contains(&t.y) {
                return None;
            }
            let phase = match t.phase {
                TouchPhase::Began => model::TouchPhase::Began,
                TouchPhase::Moved => model::TouchPhase::Moved,
                TouchPhase::Ended => model::TouchPhase::Ended,
                TouchPhase::Cancelled => model::TouchPhase::Cancelled,
            };
            Some(model::TouchPoint::new(
                t.finger,
                phase,
                model::Point::new(
                    f64::from(t.x) * shape.point_width,
                    f64::from(t.y) * shape.point_height,
                ),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_a_format_from_the_same_uninterrupted_screen_can_resume_a_waiter() {
        let screen =
            |token: &str| Screen::new("slot".into(), token.into(), CancellationToken::new());
        let mut first = screen("one");
        assert!(first.authorized("one").is_none());
        first.started();
        let mut resized = screen("one");
        assert!(resized.resize_from(&first));
        drop(first);
        let mut waiting = resized.format_ready();
        assert!(!*waiting.borrow());
        let mut again = screen("one");
        assert!(again.resize_from(&resized));
        drop(resized);
        assert!(!*waiting.borrow());
        again.started();
        assert!(waiting.wait_for(|ready| *ready).await.is_ok());

        let mut last = screen("one");
        assert!(last.resize_from(&again));
        drop(again);
        let mut other = screen("two");
        assert!(!other.resize_from(&last));
        other.started();
        assert!(!*waiting.borrow());
        last.ended.cancel();
        last.started();
        assert!(last.authorized("one").is_none());
        drop(last);
        assert!(waiting.wait_for(|ready| *ready).await.is_err());
    }

    #[test]
    fn touches_are_native_points_and_invalid_samples_fail_closed() {
        let shape = Shape {
            width: 600,
            height: 1200,
            point_width: 300.,
            point_height: 600.,
            scale: 2.,
            orientation: DeviceOrientation::Portrait,
        };
        let t = TouchPoint {
            finger: 0,
            phase: TouchPhase::Began,
            x: 0.5,
            y: 0.25,
        };
        assert_eq!(
            points(shape, &[t]).unwrap()[0].location,
            model::Point::new(150., 150.)
        );
        assert!(points(shape, &[t, TouchPoint { x: f32::NAN, ..t }]).is_none());
    }
}
