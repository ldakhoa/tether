//! Estimates the contrast of text from the screen's pixels, with WCAG's definitions of relative
//! luminance and contrast ratio.
//!
//! The accessibility tree does not say what colour text is drawn in, so the estimate reads the
//! pixels inside an element's frame: the most common colour is taken as the background, and the
//! colour that stands out most from it, among colours common enough to be strokes rather than a
//! few stray pixels, as the text. Anti-aliased edges fall between the two and are ignored, which
//! is why a full-resolution screenshot works better than one scaled to points.
//!
//! It is an estimate. A background that is not mostly one colour (a photo, a gradient, a blur)
//! gives no answer rather than a guessed one, and an element whose frame also holds a stronger
//! colour (an icon beside its text) reads as higher contrast than its text has.

use super::pixels::Pixels;
use crate::model::Rect;

/// WCAG 2 level AA for normal text.
pub const NORMAL_TEXT_MINIMUM: f64 = 4.5;
/// WCAG 2 level AA for large text (18 pt, or 14 pt bold).
pub const LARGE_TEXT_MINIMUM: f64 = 3.0;
/// Text this size or larger counts as large. Weight cannot be read from pixels, so 14 pt bold
/// is held to the normal-text minimum.
pub const LARGE_TEXT_POINTS: f64 = 18.0;

/// What the pixels of one element say.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContrastEstimate {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub ratio: f64,
    /// The tallest line of text found, in points, from the top of its tallest letters to the
    /// bottom of its descenders; `None` when no line could be measured.
    pub text_height: Option<f64>,
}

impl ContrastEstimate {
    /// Font size in points, roughly: in the system fonts a line holding both tall letters and
    /// descenders spans about nine tenths of the size, one without descenders about seven
    /// tenths; this splits the difference.
    pub fn font_size(&self) -> Option<f64> {
        self.text_height.map(|height| height / 0.8)
    }

    pub fn is_large_text(&self) -> bool {
        self.font_size()
            .is_some_and(|size| size >= LARGE_TEXT_POINTS)
    }

    /// The WCAG AA minimum for this text.
    pub fn minimum(&self) -> f64 {
        if self.is_large_text() {
            LARGE_TEXT_MINIMUM
        } else {
            NORMAL_TEXT_MINIMUM
        }
    }
}

/// Why no estimate could be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoEstimate {
    /// The frame is off the image or too small to hold text.
    OutOfImage,
    /// No colour covers enough of the frame to be its background.
    BusyBackground,
    /// Nothing in the frame stands out from the background.
    NoText,
}

/// Relative luminance of an sRGB colour (WCAG 2.2, "relative luminance").
pub fn luminance(rgb: [u8; 3]) -> f64 {
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

/// Contrast ratio of two colours, from 1 (the same) to 21 (black on white).
pub fn ratio(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The background must cover this share of the frame.
const MIN_BACKGROUND_SHARE: f64 = 0.35;
/// A colour must cover this share of the frame (and at least `MIN_STROKE_PIXELS`) to count as
/// the text's: smaller groups are edges or noise.
const MIN_STROKE_SHARE: f64 = 0.004;
const MIN_STROKE_PIXELS: u32 = 6;
/// Colours closer than this to the background are not text.
const MIN_VISIBLE_RATIO: f64 = 1.25;

/// Estimates the contrast of the text inside `frame` (points) in `pixels`, which hold `scale`
/// pixels per point.
pub fn estimate(pixels: &Pixels, frame: Rect, scale: f64) -> Result<ContrastEstimate, NoEstimate> {
    // One point in from each edge, so a border or a neighbour's edge is not read as text.
    let inset = if frame.width > 6.0 && frame.height > 6.0 {
        1.0
    } else {
        0.0
    };
    let to_px = |v: f64| (v * scale).round();
    let left = to_px(frame.x + inset).max(0.0);
    let top = to_px(frame.y + inset).max(0.0);
    let right = to_px(frame.x + frame.width - inset).min(f64::from(pixels.width));
    let bottom = to_px(frame.y + frame.height - inset).min(f64::from(pixels.height));
    if right - left < 3.0 || bottom - top < 3.0 {
        return Err(NoEstimate::OutOfImage);
    }
    let (left, top, right, bottom) = (left as u32, top as u32, right as u32, bottom as u32);

    // Colours grouped by their top five bits per channel, each group with its pixel count and
    // the sum of its colours, so a group's colour is the average of its pixels.
    let mut groups: std::collections::HashMap<u16, (u32, [u64; 3])> =
        std::collections::HashMap::new();
    for y in top..bottom {
        for x in left..right {
            let p = pixels.at(x, y);
            let key =
                (u16::from(p[0] >> 3) << 10) | (u16::from(p[1] >> 3) << 5) | u16::from(p[2] >> 3);
            let entry = groups.entry(key).or_insert((0, [0; 3]));
            entry.0 += 1;
            for c in 0..3 {
                entry.1[c] += u64::from(p[c]);
            }
        }
    }
    let total = (right - left) * (bottom - top);
    let colour = |(count, sum): (u32, [u64; 3])| -> [u8; 3] {
        let n = u64::from(count.max(1));
        [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
    };
    let (_, background_group) = groups
        .iter()
        .max_by_key(|(key, (count, _))| (*count, **key))
        .map(|(key, group)| (*key, *group))
        .expect("the frame holds pixels");
    if f64::from(background_group.0) < f64::from(total) * MIN_BACKGROUND_SHARE {
        return Err(NoEstimate::BusyBackground);
    }
    let background = colour(background_group);
    let minimum = (f64::from(total) * MIN_STROKE_SHARE).max(f64::from(MIN_STROKE_PIXELS));
    let foreground = groups
        .values()
        .filter(|(count, _)| f64::from(*count) >= minimum)
        .map(|group| colour(*group))
        .map(|c| (c, ratio(c, background)))
        .filter(|(_, r)| *r >= MIN_VISIBLE_RATIO)
        .max_by(|a, b| a.1.total_cmp(&b.1));
    let Some((foreground, contrast)) = foreground else {
        return Err(NoEstimate::NoText);
    };
    let text_height = tallest_line(pixels, (left, top, right, bottom), foreground, background)
        .map(|rows| f64::from(rows) / scale);
    Ok(ContrastEstimate {
        foreground,
        background,
        ratio: contrast,
        text_height,
    })
}

/// Rows of the tallest run of rows that hold text, where text is a pixel nearer the
/// foreground's luminance than the background's. Lines are separated by rows without any.
fn tallest_line(
    pixels: &Pixels,
    (left, top, right, bottom): (u32, u32, u32, u32),
    foreground: [u8; 3],
    background: [u8; 3],
) -> Option<u32> {
    let (fg, bg) = (luminance(foreground), luminance(background));
    let middle = (fg + bg) / 2.0;
    let is_text = |p: [u8; 3]| {
        let l = luminance(p);
        if fg > bg { l > middle } else { l < middle }
    };
    let mut tallest = 0;
    let mut run = 0;
    for y in top..bottom {
        let inked = (left..right).filter(|&x| is_text(pixels.at(x, y))).count();
        if inked > 0 {
            run += 1;
            tallest = tallest.max(run);
        } else {
            run = 0;
        }
    }
    // A run that touches the frame's top or bottom may be cut off; it is still the best guess.
    (tallest > 0).then_some(tallest)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `width`×`height` picture filled with `background`.
    pub(crate) fn canvas(width: u32, height: u32, background: [u8; 3]) -> Pixels {
        Pixels {
            width,
            height,
            rgb: background.repeat((width * height) as usize),
        }
    }

    /// Paints a rectangle, in pixels.
    pub(crate) fn fill(pixels: &mut Pixels, x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) {
        for row in y..(y + h).min(pixels.height) {
            for col in x..(x + w).min(pixels.width) {
                let i = (row as usize * pixels.width as usize + col as usize) * 3;
                pixels.rgb[i..i + 3].copy_from_slice(&rgb);
            }
        }
    }

    /// Something shaped like a line of text: vertical strokes `height` pixels tall, with
    /// anti-aliased grey edges between the stroke colour and the background.
    pub(crate) fn text(pixels: &mut Pixels, x: u32, y: u32, width: u32, height: u32, ink: [u8; 3]) {
        let edge = |p: &Pixels, col: u32, row: u32| p.at(col, row);
        let mut col = x;
        while col + 4 < x + width {
            fill(pixels, col, y, 3, height, ink);
            let bg = edge(pixels, col + 3, y);
            let mid = [
                ((u16::from(ink[0]) + u16::from(bg[0])) / 2) as u8,
                ((u16::from(ink[1]) + u16::from(bg[1])) / 2) as u8,
                ((u16::from(ink[2]) + u16::from(bg[2])) / 2) as u8,
            ];
            fill(pixels, col + 3, y, 1, height, mid);
            col += 8;
        }
    }

    #[test]
    fn luminance_and_ratio_follow_wcag() {
        assert!((ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 1e-9);
        assert!((ratio([10, 20, 30], [10, 20, 30]) - 1.0).abs() < 1e-9);
        // #767676 on white is the classic 4.54:1.
        let grey = ratio([0x76, 0x76, 0x76], [255, 255, 255]);
        assert!((grey - 4.54).abs() < 0.01, "{grey}");
        assert!((luminance([255, 0, 0]) - 0.2126).abs() < 1e-9);
    }

    #[test]
    fn reads_the_text_colour_against_the_background_and_ignores_edges() {
        // 3 px per point; a 100×20 pt label of #999 strokes on white.
        let mut p = canvas(300, 60, [255, 255, 255]);
        text(&mut p, 6, 12, 280, 36, [0x99, 0x99, 0x99]);
        let estimate = estimate(&p, Rect::new(0.0, 0.0, 100.0, 20.0), 3.0).unwrap();
        assert_eq!(estimate.background, [255, 255, 255]);
        assert_eq!(estimate.foreground, [0x99, 0x99, 0x99]);
        assert!((estimate.ratio - 2.85).abs() < 0.01, "{}", estimate.ratio);
        assert_eq!(estimate.text_height, Some(12.0));
        assert!(!estimate.is_large_text());
        assert_eq!(estimate.minimum(), NORMAL_TEXT_MINIMUM);
    }

    #[test]
    fn tall_lines_count_as_large_text() {
        let mut p = canvas(300, 120, [0, 0, 0]);
        // 15 pt from ascender to descender: about 19 pt type.
        text(&mut p, 6, 30, 280, 45, [0x80, 0x80, 0x80]);
        let estimate = estimate(&p, Rect::new(0.0, 0.0, 100.0, 40.0), 3.0).unwrap();
        assert!(estimate.is_large_text(), "{:?}", estimate.font_size());
        assert_eq!(estimate.minimum(), LARGE_TEXT_MINIMUM);
    }

    #[test]
    fn gives_no_answer_for_busy_or_empty_frames() {
        // Stripes of six colours: nothing covers a third.
        let mut busy = canvas(120, 60, [0, 0, 0]);
        for (i, shade) in [10u8, 60, 110, 160, 210, 250].iter().enumerate() {
            fill(
                &mut busy,
                i as u32 * 20,
                0,
                20,
                60,
                [*shade, 0, 255 - *shade],
            );
        }
        assert_eq!(
            estimate(&busy, Rect::new(0.0, 0.0, 40.0, 20.0), 3.0),
            Err(NoEstimate::BusyBackground)
        );
        let plain = canvas(120, 60, [240, 240, 240]);
        assert_eq!(
            estimate(&plain, Rect::new(0.0, 0.0, 40.0, 20.0), 3.0),
            Err(NoEstimate::NoText)
        );
        assert_eq!(
            estimate(&plain, Rect::new(500.0, 0.0, 40.0, 20.0), 3.0),
            Err(NoEstimate::OutOfImage)
        );
    }

    #[test]
    fn a_few_stray_pixels_are_not_text() {
        let mut p = canvas(300, 60, [255, 255, 255]);
        text(&mut p, 6, 12, 280, 36, [0x60, 0x60, 0x60]);
        // Three black pixels: too few to be the text's colour.
        fill(&mut p, 150, 5, 3, 1, [0, 0, 0]);
        let estimate = estimate(&p, Rect::new(0.0, 0.0, 100.0, 20.0), 3.0).unwrap();
        assert_eq!(estimate.foreground, [0x60, 0x60, 0x60]);
    }
}
