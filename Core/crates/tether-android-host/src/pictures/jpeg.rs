//! JPEG pictures from the emulator's own stream of screenshots. The emulator sends one whenever
//! the screen was drawn; what nobody asked for so soon is left waiting on the connection, whose
//! small window makes the emulator stop until it is read.

use std::io::Cursor;
use std::time::Duration;

use bytes::Bytes;
use image::{ImageBuffer, Rgba, RgbaImage, imageops};
use tokio::sync::{Mutex, Notify};
use tokio::time::{Instant, sleep_until, timeout_at};

use super::{Canvas, LONG_SIDE};
use crate::HostError;
use crate::grpc::{Messages, ProtoValue, ProtoWriter, fields};

/// Room for one picture of 1280 by 1280 pixels at most, so that no more than one old one waits.
const WINDOW: u32 = 4 * 1024 * 1024;
/// How long before a picture is due the reading begins: long enough to take the old ones that
/// waited and one the emulator makes afterwards.
const LEAD: Duration = Duration::from_millis(40);
/// Of 100, as on a Mac.
const QUALITY: u8 = 72;

/// One screenshot as the emulator sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shot {
    width: u32,
    height: u32,
    /// Clockwise quarter turns the emulator gave the picture.
    rotation: u8,
    pixels: Bytes,
}

/// The picture a viewer has now, to leave out one that looks the same and to send it again.
#[derive(Default)]
pub struct Still {
    shot: Option<Shot>,
    jpeg: Option<((u32, u32), Vec<u8>)>,
}

/// `ImageFormat`: RGBA with four bytes a pixel, scaled to fit a square of [`LONG_SIDE`].
fn request() -> Vec<u8> {
    let mut writer = ProtoWriter::default();
    writer.varint(1, 1);
    writer.varint(3, u64::from(LONG_SIDE));
    writer.varint(4, u64::from(LONG_SIDE));
    writer.data
}

/// Reads an `Image`; `None` while the display shows nothing.
fn shot(message: &Bytes) -> Option<Shot> {
    let number = |data: &[u8], wanted: u32| {
        fields(data)?
            .into_iter()
            .find_map(|(field, value)| match value {
                ProtoValue::Varint(value) if field == wanted => u32::try_from(value).ok(),
                _ => None,
            })
    };
    let part = |data: &[u8], wanted: u32| {
        fields(data)?
            .into_iter()
            .find_map(|(field, value)| match value {
                ProtoValue::Bytes(bytes) if field == wanted => Some(message.slice_ref(bytes)),
                _ => None,
            })
    };
    let format = part(message, 1)?;
    let (width, height) = (number(&format, 3)?, number(&format, 4)?);
    let rotation = part(&format, 2).and_then(|rotation| number(&rotation, 1));
    let pixels = part(message, 4)?;
    let size = u64::from(width) * u64::from(height) * 4;
    (size > 0 && size == pixels.len() as u64).then_some(Shot {
        width,
        height,
        rotation: (rotation.unwrap_or(0) % 4) as u8,
        pixels,
    })
}

/// Turns a screenshot back to how the screen is built and encodes it.
fn encode(shot: &Shot) -> Option<((u32, u32), Vec<u8>)> {
    let image: ImageBuffer<Rgba<u8>, &[u8]> =
        ImageBuffer::from_raw(shot.width, shot.height, &shot.pixels[..])?;
    let turned: Option<RgbaImage> = match shot.rotation {
        1 => Some(imageops::rotate270(&image)),
        2 => Some(imageops::rotate180(&image)),
        3 => Some(imageops::rotate90(&image)),
        _ => None,
    };
    let (width, height, pixels) = match &turned {
        Some(turned) => (turned.width(), turned.height(), &turned.as_raw()[..]),
        None => (shot.width, shot.height, &shot.pixels[..]),
    };
    let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
    for pixel in pixels.as_chunks::<4>().0 {
        rgb.extend_from_slice(&pixel[..3]);
    }
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut data), QUALITY)
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(((width, height), data))
}

async fn next(shots: &mut Messages) -> Result<Bytes, HostError> {
    let message = shots.next().await?;
    message.ok_or_else(|| HostError::Grpc("the stream of screenshots ended.".into()))
}

pub(super) async fn run(
    canvas: &Canvas,
    wish: &Notify,
    fps: u8,
    still: &Mutex<Still>,
) -> Result<(), HostError> {
    // One run at a time; the lock carries the picture from a broken run to the next.
    let mut still = still.lock().await;
    let grpc = (canvas.session.grpc())
        .ok_or_else(|| HostError::Grpc("this emulator has no port for it.".into()))?;
    let interval = Duration::from_secs(1) / u32::from(fps.max(1));
    let mut shots = grpc.stream("streamScreenshot", &request(), WINDOW).await?;
    let mut due = Instant::now();
    loop {
        let mut message = tokio::select! {
            biased;
            () = wish.notified() => {
                if let Some((size, jpeg)) = &still.jpeg {
                    canvas.picture(*size, true, Instant::now(), jpeg);
                }
                continue;
            }
            message = next(&mut shots) => message?,
        };
        if Instant::now() < due {
            sleep_until(due - LEAD.min(interval)).await;
            while let Ok(newer) = timeout_at(due, next(&mut shots)).await {
                message = newer?;
            }
        }
        let taken = Instant::now();
        due = taken + interval;
        let Some(shot) = shot(&message) else {
            continue;
        };
        if still.shot.as_ref() == Some(&shot) {
            continue;
        }
        let encoded = tokio::task::spawn_blocking(move || (encode(&shot), shot)).await;
        let Ok((Some((size, jpeg)), shot)) = encoded else {
            continue;
        };
        canvas.picture(size, true, taken, &jpeg);
        *still = Still {
            shot: Some(shot),
            jpeg: Some((size, jpeg)),
        };
    }
}
