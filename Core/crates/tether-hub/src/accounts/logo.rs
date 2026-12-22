//! A workspace keeps one small, re-encoded logo in its existing atomic account
//! store. The uploaded bytes, filename and metadata never enter that store.
use std::io::Cursor;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};

use super::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logo {
    version: String,
    // Fleet snapshots share this immutable payload.
    png: Arc<str>,
}

impl Logo {
    pub fn from_upload(bytes: &[u8], format: ImageFormat) -> Result<Self, Error> {
        let png = re_encoded(
            bytes,
            format,
            "Use a valid PNG or JPEG logo up to 4096 pixels on each side.",
            "Tether could not prepare this logo.",
        )?;
        Ok(Self {
            version: super::identifier(),
            png: png.into(),
        })
    }

    pub fn path(&self) -> String {
        format!("/api/account/logo/{}", self.version)
    }

    pub fn picture(&self, path: &str) -> Option<Vec<u8>> {
        if self.path() != path {
            return None;
        }
        STANDARD.decode(self.png.as_bytes()).ok()
    }
}

/// An uploaded picture made small and written anew as PNG, in base64. `unusable` and `unprepared`
/// say what went wrong.
pub(super) fn re_encoded(
    bytes: &[u8],
    format: ImageFormat,
    unusable: &'static str,
    unprepared: &'static str,
) -> Result<String, Error> {
    let invalid = Error::Invalid("Choose a complete PNG or JPEG image.");
    let complete = match format {
        ImageFormat::Png => bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82"),
        ImageFormat::Jpeg => bytes.ends_with(&[0xff, 0xd9]),
        _ => false,
    };
    if !complete || image::guess_format(bytes).ok() != Some(format) {
        return Err(invalid);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    // A small upload can still describe a very large bitmap. Limit both
    // dimensions and decoding work before allocating the picture.
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().map_err(|_| Error::Invalid(unusable))?;
    let thumbnail = if picture.width() > 96 || picture.height() > 96 {
        picture.thumbnail(96, 96)
    } else {
        picture
    };
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(thumbnail.to_rgba8())
        .write_to(&mut output, ImageFormat::Png)
        .map_err(|_| Error::Invalid(unprepared))?;
    Ok(STANDARD.encode(output.into_inner()))
}
