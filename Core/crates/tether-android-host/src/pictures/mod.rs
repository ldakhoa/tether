//! The emulator's screen as a stream of pictures for somebody who watches it, as JPEG
//! ([`jpeg`]) or H.264 ([`h264`]). Both send the picture as the screen is built, never turned:
//! how the device is held is told beside it. A stream ends with the lease and never makes its
//! release wait.

pub mod h264;
pub mod jpeg;

use std::sync::Arc;
use std::time::Duration;

use tether_core::device::DeviceSession;
use tether_core::model::DeviceError;
use tether_core::orientation::DeviceOrientation;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};

use crate::HostError;
use crate::session::AndroidSession;

/// The longest side of a picture, as on a Mac.
pub const LONG_SIDE: u32 = 1280;
/// The first pause after a source broke. It doubles up to [`LONGEST_PAUSE`].
const PAUSE: Duration = Duration::from_millis(250);
const LONGEST_PAUSE: Duration = Duration::from_secs(2);
/// A source that breaks again and again for this long without a picture is gone.
const PATIENCE: Duration = Duration::from_secs(15);
/// How long the first H.264 picture may take, new tries included.
const FIRST_LIMIT: Duration = Duration::from_secs(9);
/// So many starts without a picture before the first one mean that the device cannot encode.
const TRIES: u8 = 2;
/// After the picture changed: how long a turn of the screen takes, and the least time between two
/// questions about it.
const TURNING: Duration = Duration::from_millis(400);
const ASKING: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    H264,
    /// At most so many a second, and only when the picture changed.
    Jpeg {
        fps: u8,
    },
}

/// What the pictures that follow look like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub point_width: f64,
    pub point_height: f64,
    pub scale: f64,
    pub orientation: DeviceOrientation,
}

/// Where the pictures go. Nothing here waits: a sink that is read too slowly drops pictures.
pub trait Sink: Send + Sync + 'static {
    fn shape(&self, shape: Shape);
    /// The device was turned. The pictures stay as they are.
    fn turned(&self, orientation: DeviceOrientation);
    /// `micros` runs forward from the start of the stream.
    fn picture(&self, key: bool, micros: u64, data: &[u8]);
    /// The screen is gone. Said once, and nothing after it.
    fn end(&self);
}

/// Why no stream was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The device cannot make this kind of pictures; the other kind may work.
    NoEncoder,
    /// The device gives no pictures at all.
    NoScreen,
}

/// An open stream. Dropping it stops the pictures.
#[derive(Debug)]
pub struct Stream {
    task: JoinHandle<()>,
    wish: Arc<Notify>,
}

impl Stream {
    /// The next picture is to be one that needs none before it.
    pub fn keyframe(&self) {
        self.wish.notify_one();
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Starts sending the screen of `session` to `sink`, its shape first. For H.264 it returns once
/// there was a picture, because only that shows that the device can encode.
pub async fn open(
    session: Arc<AndroidSession>,
    kind: Kind,
    sink: Arc<dyn Sink>,
) -> Result<Stream, Refusal> {
    match kind {
        Kind::H264 if !session.has_helper() => return Err(Refusal::NoEncoder),
        Kind::Jpeg { .. } if session.grpc().is_none() => return Err(Refusal::NoScreen),
        _ => {}
    }
    let gate = session.gate().clone();
    let wish = Arc::new(Notify::new());
    let (first, came) = oneshot::channel();
    let task = tokio::spawn({
        let wish = wish.clone();
        async move {
            let canvas = Canvas::new(session, sink, first);
            let source = match kind {
                Kind::H264 => Source::H264,
                Kind::Jpeg { fps } => Source::Jpeg {
                    fps,
                    still: Box::default(),
                },
            };
            tokio::select! {
                () = canvas.keep(&source, &wish) => {}
                // The pictures of H.264 come with how the device is turned.
                () = canvas.follow_turns(), if kind != Kind::H264 => {}
            }
            canvas.sink.end();
        }
    });
    let stream = Stream { task, wish };
    if kind == Kind::H264 {
        match timeout(FIRST_LIMIT, came).await {
            Ok(Ok(())) => {}
            // It ended without a picture.
            Ok(Err(_)) if !gate.is_ended() => return Err(Refusal::NoEncoder),
            _ => return Err(Refusal::NoScreen),
        }
    }
    Ok(stream)
}

/// Since when a source only breaks. A screen that stands still gives no picture either, so the
/// time counts from the first break and not from the last picture.
#[derive(Default)]
struct Patience {
    broken: Option<Instant>,
}

impl Patience {
    /// The source broke at `now` after it ran since `began`; says whether to try again.
    fn lasts(&mut self, began: Instant, now: Instant, gave_picture: bool) -> bool {
        if gave_picture || now - began > PATIENCE {
            self.broken = None;
        }
        now - *self.broken.get_or_insert(now) <= PATIENCE
    }
}

/// Where the pictures come from.
enum Source {
    H264,
    Jpeg {
        fps: u8,
        /// What the viewer has, from one run to the next.
        still: Box<tokio::sync::Mutex<jpeg::Still>>,
    },
}

/// What both kinds of pictures share.
pub(crate) struct Canvas {
    pub session: Arc<AndroidSession>,
    sink: Arc<dyn Sink>,
    started: Instant,
    state: std::sync::Mutex<Told>,
    changed: Notify,
}

struct Told {
    shape: Option<Shape>,
    orientation: DeviceOrientation,
    /// When the last picture came, or the stream began.
    last: Instant,
    /// Told of the first picture.
    first: Option<oneshot::Sender<()>>,
    failures: u8,
    /// Nothing more can come.
    over: bool,
}

impl Canvas {
    fn new(session: Arc<AndroidSession>, sink: Arc<dyn Sink>, first: oneshot::Sender<()>) -> Self {
        let now = Instant::now();
        Self {
            state: std::sync::Mutex::new(Told {
                shape: None,
                orientation: session.orientation(),
                last: now,
                first: Some(first),
                failures: 0,
                over: false,
            }),
            session,
            sink,
            started: now,
            changed: Notify::new(),
        }
    }

    fn told(&self) -> std::sync::MutexGuard<'_, Told> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Microseconds since the stream began.
    pub fn micros(&self, at: Instant) -> u64 {
        u64::try_from(at.duration_since(self.started).as_micros()).unwrap_or(u64::MAX)
    }

    /// Sends one picture of `width` by `height`, after its shape when that is new.
    pub fn picture(&self, (width, height): (u32, u32), key: bool, at: Instant, data: &[u8]) {
        let mut told = self.told();
        let size = told.shape.map(|shape| (shape.width, shape.height));
        if size != Some((width, height)) {
            let display = self.session.display_info();
            let points = display.map(|info| info.point_size());
            let shape = Shape {
                width,
                height,
                point_width: points.map_or(f64::from(width), |size| size.width),
                point_height: points.map_or(f64::from(height), |size| size.height),
                scale: display.map_or(1.0, |info| info.scale),
                orientation: told.orientation,
            };
            told.shape = Some(shape);
            self.sink.shape(shape);
        }
        told.last = at;
        self.sink.picture(key, self.micros(at), data);
        if let Some(first) = told.first.take() {
            let _ = first.send(());
        }
        drop(told);
        self.changed.notify_one();
    }

    /// The device is turned like this now.
    pub fn turned(&self, orientation: DeviceOrientation) {
        let mut told = self.told();
        if told.orientation == orientation {
            return;
        }
        told.orientation = orientation;
        // Before the first picture, its shape says it.
        if let Some(shape) = &mut told.shape {
            shape.orientation = orientation;
            self.sink.turned(orientation);
        }
    }

    /// The device can make no such pictures.
    pub fn give_up(&self) {
        self.told().over = true;
    }

    /// A source ended. Without any picture yet, a second time is enough.
    pub fn count_failure(&self) {
        let mut told = self.told();
        told.failures = told.failures.saturating_add(1);
        if told.first.is_some() && told.failures >= TRIES {
            told.over = true;
        }
    }

    /// Runs a source again and again until the lease is over or it stays without pictures.
    async fn keep(&self, source: &Source, wish: &Notify) {
        let mut pause = PAUSE;
        let mut patience = Patience::default();
        loop {
            let began = Instant::now();
            let before = self.told().last;
            let run = async {
                match source {
                    Source::H264 => h264::run(self, wish).await,
                    Source::Jpeg { fps, still } => jpeg::run(self, wish, *fps, still).await,
                }
            };
            let ran = self.session.gate().stream(run).await;
            if matches!(ran, Err(HostError::Ended | HostError::Gone)) {
                return;
            }
            let (last, over) = {
                let told = self.told();
                (told.last, told.over)
            };
            let gave_picture = last > before;
            if over || !patience.lasts(began, Instant::now(), gave_picture) {
                return;
            }
            if gave_picture {
                pause = PAUSE;
            }
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// Says when the device was turned. A turn changes the picture, so a still screen is not
    /// asked about.
    async fn follow_turns(&self) {
        loop {
            self.changed.notified().await;
            tokio::time::sleep(TURNING).await;
            match self.session.current_orientation().await {
                Ok(now) => self.turned(now),
                Err(DeviceError::Cancelled) => return,
                Err(_) => {}
            }
            tokio::time::sleep(ASKING).await;
        }
    }
}

#[cfg(test)]
mod tests;
