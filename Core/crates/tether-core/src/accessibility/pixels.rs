//! The screen's pixels, for the contrast check: an RGB buffer read from the app's own bitmap or
//! decoded from the PNG a session's screenshot is encoded as.
//!
//! The decoder covers what screenshots are written as (8- or 16-bit greyscale, RGB, palette and
//! their alpha forms, not interlaced). It exists so the core needs no image library for one
//! check; anything else is reported as unreadable and the check is skipped.

use std::io::Read;

use flate2::read::ZlibDecoder;

/// An opaque picture of the screen, three bytes (red, green, blue) per pixel, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Screens are at most a few million pixels; anything far larger is not a screenshot.
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

impl Pixels {
    /// From tightly packed RGBA bytes (four per pixel); alpha is ignored, a screen is opaque.
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let count = (width as usize).checked_mul(height as usize)?;
        if rgba.len() < count * 4 {
            return None;
        }
        let rgb = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .take(count)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        Some(Self { width, height, rgb })
    }

    /// The red, green and blue of the pixel at column `x`, row `y`.
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let i = (y as usize * self.width as usize + x as usize) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// Decodes a PNG. The error is a short reason, for the audit's notes.
    pub fn from_png(data: &[u8]) -> Result<Self, String> {
        const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        if data.len() < 8 || data[..8] != SIGNATURE {
            return Err("the screenshot is not a PNG".into());
        }
        let mut header: Option<Header> = None;
        let mut palette: Vec<[u8; 3]> = Vec::new();
        let mut compressed: Vec<u8> = Vec::new();
        let mut rest = &data[8..];
        while rest.len() >= 12 {
            let length = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let kind = &rest[4..8];
            if rest.len() < 12 + length {
                return Err("the PNG is cut short".into());
            }
            let body = &rest[8..8 + length];
            match kind {
                b"IHDR" => header = Some(Header::parse(body)?),
                b"PLTE" => palette = body.as_chunks::<3>().0.to_vec(),
                b"IDAT" => compressed.extend_from_slice(body),
                b"IEND" => break,
                _ => {}
            }
            rest = &rest[12 + length..];
        }
        let header = header.ok_or("the PNG has no header")?;
        let raw = inflate(&compressed, header.raw_len())?;
        let rows = unfilter(&raw, &header)?;
        header.to_rgb(&rows, &palette)
    }

    /// Encodes the RGB buffer as an 8-bit RGB PNG with valid chunk CRCs.
    pub fn to_png(&self) -> Vec<u8> {
        encode_png_with_filter(self, 1)
    }
}

#[derive(Debug, Clone, Copy)]
struct Header {
    width: u32,
    height: u32,
    bit_depth: u8,
    color_type: u8,
}

impl Header {
    fn parse(body: &[u8]) -> Result<Self, String> {
        if body.len() < 13 {
            return Err("the PNG header is cut short".into());
        }
        let width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        let height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
        let header = Self {
            width,
            height,
            bit_depth: body[8],
            color_type: body[9],
        };
        if body[12] != 0 {
            return Err("interlaced PNGs are not read".into());
        }
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err("the PNG's size is not a screen's".into());
        }
        let supported = match header.color_type {
            3 => header.bit_depth == 8,
            0 | 2 | 4 | 6 => matches!(header.bit_depth, 8 | 16),
            _ => false,
        };
        if !supported {
            return Err(format!(
                "PNGs of colour type {} at {} bits are not read",
                header.color_type, header.bit_depth
            ));
        }
        Ok(header)
    }

    /// Samples per pixel.
    fn channels(&self) -> usize {
        match self.color_type {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        }
    }

    fn bytes_per_pixel(&self) -> usize {
        self.channels() * usize::from(self.bit_depth / 8)
    }

    fn stride(&self) -> usize {
        self.width as usize * self.bytes_per_pixel()
    }

    /// The decompressed size: every row with its filter byte.
    fn raw_len(&self) -> usize {
        (self.stride() + 1) * self.height as usize
    }

    fn to_rgb(self, rows: &[u8], palette: &[[u8; 3]]) -> Result<Pixels, String> {
        let bpp = self.bytes_per_pixel();
        // 16-bit samples keep their high byte.
        let sample =
            |pixel: &[u8], channel: usize| pixel[channel * usize::from(self.bit_depth / 8)];
        let mut rgb = Vec::with_capacity(self.width as usize * self.height as usize * 3);
        for pixel in rows.chunks_exact(bpp) {
            match self.color_type {
                0 | 4 => {
                    let grey = sample(pixel, 0);
                    rgb.extend_from_slice(&[grey, grey, grey]);
                }
                3 => {
                    let entry = palette
                        .get(usize::from(pixel[0]))
                        .ok_or("the PNG's palette is too short")?;
                    rgb.extend_from_slice(entry);
                }
                _ => rgb.extend_from_slice(&[sample(pixel, 0), sample(pixel, 1), sample(pixel, 2)]),
            }
        }
        Ok(Pixels {
            width: self.width,
            height: self.height,
            rgb,
        })
    }
}

fn inflate(compressed: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut raw = Vec::with_capacity(expected);
    ZlibDecoder::new(compressed)
        .take(expected as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "the PNG's image data is damaged".to_owned())?;
    if raw.len() < expected {
        return Err("the PNG's image data is cut short".into());
    }
    Ok(raw)
}

/// Undoes the per-row filters (PNG specification, section 9) and drops the filter bytes.
fn unfilter(raw: &[u8], header: &Header) -> Result<Vec<u8>, String> {
    let stride = header.stride();
    let bpp = header.bytes_per_pixel();
    let mut out = vec![0u8; stride * header.height as usize];
    for row in 0..header.height as usize {
        let filter = raw[row * (stride + 1)];
        let line = &raw[row * (stride + 1) + 1..(row + 1) * (stride + 1)];
        let (done, current) = out.split_at_mut(row * stride);
        let previous = if row == 0 {
            None
        } else {
            Some(&done[(row - 1) * stride..])
        };
        let current = &mut current[..stride];
        for i in 0..stride {
            let left = if i >= bpp { current[i - bpp] } else { 0 };
            let up = previous.map_or(0, |p| p[i]);
            let up_left = match previous {
                Some(p) if i >= bpp => p[i - bpp],
                _ => 0,
            };
            let predicted = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, up_left),
                other => return Err(format!("the PNG uses an unknown row filter {other}")),
            };
            current[i] = line[i].wrapping_add(predicted);
        }
    }
    Ok(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let pa = (p - i16::from(a)).abs();
    let pb = (p - i16::from(b)).abs();
    let pc = (p - i16::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Encodes `pixels` as an 8-bit RGB PNG using row `filter` (0..=4) and IEEE CRC-32 chunk checksums.
pub(crate) fn encode_png_with_filter(pixels: &Pixels, filter: u8) -> Vec<u8> {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    let stride = pixels.width as usize * 3;
    let mut raw = Vec::with_capacity((stride + 1) * pixels.height as usize);
    for row in 0..pixels.height as usize {
        raw.push(filter);
        let line = &pixels.rgb[row * stride..(row + 1) * stride];
        let previous = (row > 0).then(|| &pixels.rgb[(row - 1) * stride..row * stride]);
        for i in 0..stride {
            let left = if i >= 3 { line[i - 3] } else { 0 };
            let up = previous.map_or(0, |p| p[i]);
            let up_left = match previous {
                Some(p) if i >= 3 => p[i - 3],
                _ => 0,
            };
            let predicted = match filter {
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, up_left),
                _ => 0,
            };
            raw.push(line[i].wrapping_sub(predicted));
        }
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&raw).unwrap();
    let compressed = encoder.finish().unwrap();
    let chunk = |kind: &[u8; 4], body: &[u8]| {
        let mut out = Vec::with_capacity(12 + body.len());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&png_crc(kind, body).to_be_bytes());
        out
    };
    let mut header = pixels.width.to_be_bytes().to_vec();
    header.extend_from_slice(&pixels.height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend(chunk(b"IHDR", &header));
    png.extend(chunk(b"IDAT", &compressed));
    png.extend(chunk(b"IEND", &[]));
    png
}

/// IEEE 802.3 CRC-32 over a PNG chunk's type and data bytes.
fn png_crc(kind: &[u8; 4], body: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in kind.iter().chain(body.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// A PNG of `pixels` (8-bit RGB, every row filtered with `filter`), for tests here and in other
/// modules.
#[cfg(test)]
pub(crate) fn encode_png(pixels: &Pixels, filter: u8) -> Vec<u8> {
    encode_png_with_filter(pixels, filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Pixels {
        let mut rgb = Vec::new();
        for y in 0..height {
            for x in 0..width {
                rgb.extend_from_slice(&[(x * 7) as u8, (y * 13) as u8, ((x + y) * 3) as u8]);
            }
        }
        Pixels { width, height, rgb }
    }

    #[test]
    fn decodes_every_row_filter() {
        let pixels = gradient(17, 9);
        for filter in 0..=4 {
            let decoded = Pixels::from_png(&encode_png(&pixels, filter)).unwrap();
            assert_eq!(decoded, pixels, "filter {filter}");
        }
    }

    #[test]
    fn rejects_what_is_not_a_readable_png() {
        assert_eq!(
            Pixels::from_png(b"GIF89a").unwrap_err(),
            "the screenshot is not a PNG"
        );
        let mut png = encode_png(&gradient(4, 4), 0);
        // Interlace method 1.
        png[8 + 8 + 12] = 1;
        assert_eq!(
            Pixels::from_png(&png).unwrap_err(),
            "interlaced PNGs are not read"
        );
        let png = encode_png(&gradient(4, 4), 0);
        assert_eq!(
            Pixels::from_png(&png[..png.len() - 30]).unwrap_err(),
            "the PNG is cut short"
        );
    }

    #[test]
    fn reads_rgba_buffers() {
        let rgba = [1, 2, 3, 255, 4, 5, 6, 0];
        let pixels = Pixels::from_rgba(2, 1, &rgba).unwrap();
        assert_eq!(pixels.at(1, 0), [4, 5, 6]);
        assert!(Pixels::from_rgba(3, 1, &rgba).is_none());
    }
}
