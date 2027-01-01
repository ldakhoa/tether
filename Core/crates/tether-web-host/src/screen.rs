//! Where the pictures of a stream come from.
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tether_core::device::DeviceSession;
use tether_core::model::{DeviceResult, ImageFormat, ImageResolution, ScreenshotRequest};
use tokio::sync::Mutex;

/// One picture of a device's display, in its native orientation.
pub struct Picture {
    /// Grows with every new picture of this screen. Never 0.
    pub sequence: u64,
    /// How long ago the device showed it.
    pub age: Duration,
    pub pixels: Pixels,
}

pub enum Pixels {
    /// Rows of `stride` bytes, top row first, each pixel blue, green, red and one unused byte.
    Bgra {
        width: u32,
        height: u32,
        stride: u32,
        rows: Vec<u8>,
    },
    /// A JPEG, already at the size the stream asked for.
    Jpeg(Vec<u8>),
}

/// A display that hands out its pictures as they change.
#[async_trait]
pub trait LiveScreen: Send + Sync {
    /// The newest picture, as soon as there is a newer one than `after`; 0 asks for the one on
    /// the display now.
    async fn next(&self, after: u64) -> DeviceResult<Picture>;
}

/// Finds the live display of a device.
#[async_trait]
pub trait Screens: Send + Sync {
    /// `None` when the device has none, so its stream is made of screenshots.
    async fn open(&self, device_id: &str) -> Option<Arc<dyn LiveScreen>>;
}

/// A screen made of screenshots: a picture whenever the last one is taken and looks different.
pub(crate) struct Screenshots {
    session: Arc<dyn DeviceSession>,
    long_side: u32,
    last: Mutex<(u64, Vec<u8>)>,
}

/// A screenshot starts a program on some hosts, so a still screen is not asked more often.
const BETWEEN_SCREENSHOTS: Duration = Duration::from_millis(400);

impl Screenshots {
    pub fn new(session: Arc<dyn DeviceSession>, long_side: u32) -> Self {
        Self {
            session,
            long_side,
            last: Mutex::default(),
        }
    }
}

#[async_trait]
impl LiveScreen for Screenshots {
    async fn next(&self, after: u64) -> DeviceResult<Picture> {
        let request =
            ScreenshotRequest::new(ImageFormat::Jpeg { quality: 0.8 }, ImageResolution::Native)
                .limited((self.long_side > 0).then_some(self.long_side));
        let mut last = self.last.lock().await;
        loop {
            let picture = self.session.screenshot(request).await?.data;
            if last.1 != picture {
                *last = (last.0 + 1, picture);
            }
            if last.0 > after {
                return Ok(Picture {
                    sequence: last.0,
                    age: Duration::ZERO,
                    pixels: Pixels::Jpeg(last.1.clone()),
                });
            }
            tokio::time::sleep(BETWEEN_SCREENSHOTS).await;
        }
    }
}
