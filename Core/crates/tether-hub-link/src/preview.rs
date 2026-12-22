//! One still of a device's screen for the hub's fleet page, from a Mac started with
//! `tether serve --screen-previews`.
//!
//! The hub asks for one device at a time ([`crate::protocol::HubMessage::ScreenPreview`]) and
//! only a Mac that lists [`crate::protocol::FEATURE_SCREEN_PREVIEWS`]. The Mac decides again
//! whether the device may be pictured, before and after it takes the still, and answers either
//! with a small JPEG or with nothing: it never says why, because the reason can be a person.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// The longest side of a preview, in pixels.
pub const EDGE: u32 = 320;
/// The largest preview, in bytes.
pub const LIMIT: usize = 64 * 1024;
/// How many stills a hub asks one Mac for at once, and a Mac takes at once.
pub const AT_ONCE: usize = 4;

/// Whether `data` is a JPEG small enough for a preview, both in bytes and in pixels.
pub fn valid(data: &[u8]) -> bool {
    data.len() <= LIMIT
        && jpeg_size(data).is_some_and(|(width, height)| {
            (1..=EDGE).contains(&width.max(height)) && width.min(height) > 0
        })
}

/// The still as the control channel carries it, or none when it is no valid preview.
pub fn encode(data: &[u8]) -> Option<String> {
    valid(data).then(|| STANDARD.encode(data))
}

/// The still a Mac sent, or none when it is no valid preview.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    if text.len() > LIMIT.div_ceil(3) * 4 {
        return None;
    }
    STANDARD.decode(text).ok().filter(|data| valid(data))
}

/// The width and height in a JPEG's frame header.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xFF, 0xD8]) || !data.ends_with(&[0xFF, 0xD9]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        match marker {
            // A fill byte before a marker.
            0xFF => {
                at += 1;
                continue;
            }
            // The picture starts, or ends, without a frame header.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let number = |at: usize| {
            Some(u32::from(u16::from_be_bytes([
                *data.get(at)?,
                *data.get(at + 1)?,
            ])))
        };
        // Frame headers, without the tables that share their range (DHT, JPG, DAC).
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            return Some((number(at + 7)?, number(at + 5)?));
        }
        let length = number(at + 2)?;
        if length < 2 {
            return None;
        }
        at += 2 + length as usize;
    }
}

/// A JPEG header of this size followed by `padding` bytes, for tests: it says what a preview's
/// checks read and holds no picture.
#[doc(hidden)]
pub fn sample(width: u16, height: u16, padding: usize) -> Vec<u8> {
    let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 11, 8];
    data.extend(height.to_be_bytes());
    data.extend(width.to_be_bytes());
    data.extend([1, 1, 0x11, 0, 0xFF, 0xDA]);
    data.resize(data.len() + padding, 0x20);
    data.extend([0xFF, 0xD9]);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_small_jpeg_is_a_preview() {
        let good = sample(147, 320, 100);
        assert!(valid(&good));
        assert_eq!(decode(&encode(&good).unwrap()), Some(good.clone()));
        assert!(!valid(&sample(321, 100, 0)));
        assert!(!valid(&sample(100, 321, 0)));
        assert!(!valid(&sample(0, 100, 0)));
        assert!(!valid(&sample(100, 100, LIMIT)));
        let largest = sample(100, 100, LIMIT - sample(100, 100, 0).len());
        assert_eq!(largest.len(), LIMIT);
        assert!(decode(&encode(&largest).unwrap()).is_some());
    }

    #[test]
    fn a_broken_picture_is_refused_and_never_read_past_its_end() {
        let good = sample(147, 320, 0);
        for end in 0..good.len() {
            assert!(!valid(&good[..end]), "cut at {end}");
        }
        assert!(!valid(b"\x89PNG\r\n\x1a\n"));
        assert!(!valid(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0, 0xFF, 0xD9]));
        assert!(!valid(&[0xFF, 0xD8, 0xFF, 0xFF, 0xFF, 0xFF, 0xD9]));
        assert_eq!(decode("not base64"), None);
        assert_eq!(decode(&"A".repeat(LIMIT * 2)), None);
        assert_eq!(encode(b"text"), None);
    }
}
