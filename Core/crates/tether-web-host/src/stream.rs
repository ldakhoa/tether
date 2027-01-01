//! One live picture of a device on its way to the page: each new picture of the display becomes
//! a JPEG, which every browser decodes by itself, and waits while the browser is behind.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder};
use tether_core::device::DeviceSession;
use tether_core::model::{DeviceError, DeviceResult, DisplayInfo};
use tether_remote::messages::{
    HostMessage, Orientation, StreamInfo, StreamRequest, VideoCodec, VideoFrame,
};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::client::Link;
use crate::map;
use crate::screen::{LiveScreen, Picture, Pixels};

/// Pictures on their way at once. A third one would only make the picture on the page older.
const UNDERWAY: u64 = 2;
/// A client that does not acknowledge pictures is held back by what still waits to be sent.
const WAITING_BYTES: usize = 512 * 1024;
/// How often a still display is checked for having been turned.
const TURN_CHECK: Duration = Duration::from_millis(300);
/// Errors in a row after which a stream gives up.
const MAX_ERRORS: u32 = 5;
const BEST_QUALITY: u8 = 80;
const WORST_QUALITY: u8 = 42;

static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// This host's clock, in microseconds, which the page compares with its own.
pub(crate) fn clock() -> u64 {
    u64::try_from(STARTED.elapsed().as_micros()).unwrap_or(u64::MAX)
}

pub(crate) struct Stream {
    pub device_id: String,
    pub info: StreamInfo,
    sent: AtomicU64,
    acknowledged: AtomicU64,
    wake: Notify,
    /// The page asked for a picture although nothing changed.
    again: AtomicBool,
    pub end: CancellationToken,
}

impl Stream {
    pub fn new(
        id: u32,
        request: &StreamRequest,
        session: &dyn DeviceSession,
        end: CancellationToken,
    ) -> DeviceResult<Self> {
        let display = session
            .display_info()
            .ok_or_else(|| DeviceError::Unsupported("a live display".into()))?;
        let (width, height) = fitted(&display, request.max_long_side);
        let points = display.point_size();
        Ok(Self {
            device_id: request.device_id.clone(),
            info: StreamInfo {
                stream_id: id,
                device_id: request.device_id.clone(),
                codec: VideoCodec::Mjpeg,
                width,
                height,
                point_width: points.width as f32,
                point_height: points.height as f32,
                orientation: map::orientation(session.orientation()),
                capabilities: map::capabilities(session.capabilities()),
            },
            sent: AtomicU64::new(0),
            acknowledged: AtomicU64::new(0),
            wake: Notify::new(),
            again: AtomicBool::new(false),
            end,
        })
    }

    pub fn acknowledge(&self, sequence: u64) {
        self.acknowledged.fetch_max(sequence, Ordering::AcqRel);
        self.wake.notify_one();
    }

    pub fn show_again(&self) {
        self.again.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    /// Sends pictures until the stream ends. The error is for the person.
    pub async fn run(
        &self,
        request: &StreamRequest,
        session: Arc<dyn DeviceSession>,
        screen: Arc<dyn LiveScreen>,
        link: &Link,
    ) -> Result<(), String> {
        let between = Duration::from_secs(1) / u32::from(request.max_fps.clamp(1, 60));
        let mut orientation = self.info.orientation;
        let (mut seen, mut errors, mut quality) = (0, 0, BEST_QUALITY);
        let mut next = Instant::now();
        // Kept over the checks below: on some hosts one picture takes longer than they wait.
        let mut reading = None;
        loop {
            let held = self.room(link).await;
            quality = if held {
                quality.saturating_sub(4).max(WORST_QUALITY)
            } else {
                (quality + 1).min(BEST_QUALITY)
            };
            tokio::time::sleep_until(next).await;
            if self.again.swap(false, Ordering::AcqRel) {
                (seen, reading) = (0, None);
            }
            let wanted = reading.get_or_insert_with(|| {
                let screen = screen.clone();
                Box::pin(async move { screen.next(seen).await })
            });
            let picture = tokio::select! {
                picture = wanted => Some(picture),
                () = self.wake.notified() => None,
                () = tokio::time::sleep(TURN_CHECK) => None,
            };
            let now = map::orientation(session.orientation());
            if now != orientation {
                orientation = now;
                self.turned(now, link);
            }
            let Some(picture) = picture else { continue };
            reading = None;
            let picture = match picture {
                Ok(picture) => picture,
                Err(error) if errors >= MAX_ERRORS => return Err(error.to_string()),
                Err(_) => {
                    errors += 1;
                    tokio::time::sleep(TURN_CHECK).await;
                    continue;
                }
            };
            errors = 0;
            seen = picture.sequence;
            next = Instant::now() + between;
            let shown = clock().saturating_sub(picture.age.as_micros() as u64);
            let (width, height) = (self.info.width, self.info.height);
            let data = tokio::task::spawn_blocking(move || encode(picture, width, height, quality))
                .await
                .map_err(|_| "The picture could not be made.")??;
            let sequence = self.sent.fetch_add(1, Ordering::AcqRel) + 1;
            link.send(HostMessage::VideoFrame(VideoFrame {
                stream_id: self.info.stream_id,
                sequence,
                capture_time_us: shown,
                keyframe: true,
                parameter_sets: Vec::new(),
                data,
            }));
        }
    }

    /// Waits until the browser can take another picture, and says whether it had to.
    async fn room(&self, link: &Link) -> bool {
        let mut waited = false;
        loop {
            let behind = if link.version() >= 18 {
                let sent = self.sent.load(Ordering::Acquire);
                sent - self.acknowledged.load(Ordering::Acquire).min(sent) >= UNDERWAY
            } else {
                link.waiting() > WAITING_BYTES
            };
            if !behind {
                return waited;
            }
            waited = true;
            let _ = tokio::time::timeout(Duration::from_millis(20), self.wake.notified()).await;
        }
    }

    fn turned(&self, orientation: Orientation, link: &Link) {
        link.send(HostMessage::OrientationChanged {
            stream_id: self.info.stream_id,
            orientation,
        });
    }
}

/// The size of the pictures: the display's, or smaller when the page shows less.
fn fitted(display: &DisplayInfo, long_side: u32) -> (u32, u32) {
    let longest = display.pixel_width.max(display.pixel_height).max(1.0);
    let scale = if long_side > 0 {
        (f64::from(long_side) / longest).min(1.0)
    } else {
        1.0
    };
    let side = |pixels: f64| (pixels * scale).round().max(1.0) as u32;
    (side(display.pixel_width), side(display.pixel_height))
}

fn encode(picture: Picture, width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let (from_width, from_height, stride, rows) = match picture.pixels {
        Pixels::Jpeg(data) => return Ok(data),
        Pixels::Bgra {
            width,
            height,
            stride,
            rows,
        } => (width as usize, height as usize, stride as usize, rows),
    };
    if from_width == 0
        || from_height == 0
        || rows.len() < stride * from_height
        || stride < from_width * 4
    {
        return Err("The display sent an incomplete picture.".into());
    }
    // A display that changed its size meanwhile is fitted into the size the page was told.
    let (width, height) = (width as usize, height as usize);
    let rgb = if (width, height) == (from_width, from_height) {
        rows.chunks_exact(stride)
            .take(height)
            .flat_map(|row| row[..width * 4].as_chunks::<4>().0)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
            .collect()
    } else {
        shrink(&rows, stride, (from_width, from_height), (width, height))
    };
    let mut data = Vec::with_capacity(width * height / 4);
    JpegEncoder::new_with_quality(&mut data, quality)
        .write_image(&rgb, width as u32, height as u32, ColorType::Rgb8.into())
        .map_err(|error| format!("The picture could not be made: {error}"))?;
    Ok(data)
}

/// Every pixel of the smaller picture is the average of those it covers, which keeps text
/// readable. The result is red, green and blue.
fn shrink(rows: &[u8], stride: usize, from: (usize, usize), to: (usize, usize)) -> Vec<u8> {
    let edges = |from: usize, to: usize| -> Vec<(usize, usize)> {
        (0..to)
            .map(|index| {
                let start = index * from / to;
                (start, ((index + 1) * from / to).max(start + 1))
            })
            .collect()
    };
    let columns = edges(from.0, to.0);
    let mut sums = vec![[0u32; 3]; to.0];
    let mut out = Vec::with_capacity(to.0 * to.1 * 3);
    for (top, bottom) in edges(from.1, to.1) {
        sums.fill([0; 3]);
        for row in rows[top * stride..].chunks(stride).take(bottom - top) {
            for (sum, &(left, right)) in sums.iter_mut().zip(&columns) {
                for pixel in row[left * 4..right * 4].as_chunks::<4>().0 {
                    sum[0] += u32::from(pixel[2]);
                    sum[1] += u32::from(pixel[1]);
                    sum[2] += u32::from(pixel[0]);
                }
            }
        }
        for (sum, &(left, right)) in sums.iter().zip(&columns) {
            let count = ((right - left) * (bottom - top)) as u32;
            out.extend(sum.map(|value| (value / count) as u8));
        }
    }
    out
}
