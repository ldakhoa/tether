//! Pure-Rust rasterizer for marked review screenshots and per-note zoomed crops.
//!
//! Operates directly on [`Pixels`] so `tether-core` needs no extra image crates and produces valid
//! PNG files across the Mac app, standalone daemon, browser page, and tests.

use crate::accessibility::pixels::Pixels;
use crate::model::{Point, Rect, Size};
use crate::review::model::{AnnotationShape, ReviewNote, normalize_rect};

/// Extra margin around a note's bounding box in upright device points when cropping.
const CROP_PADDING_PT: f64 = 24.0;
/// Minimum crop dimensions in upright device points so small icons retain surrounding context.
const MIN_CROP_WIDTH_PT: f64 = 80.0;
const MIN_CROP_HEIGHT_PT: f64 = 56.0;

/// Computes the crop rectangle (in upright device points) for a note on a screen of `screen_size`.
pub fn compute_crop_rect(note: &ReviewNote, screen_size: Size) -> Option<Rect> {
    if screen_size.width <= 0.0 || screen_size.height <= 0.0 {
        return None;
    }
    let bounds = note.bounding_box()?;
    let mut x = bounds.x - CROP_PADDING_PT;
    let mut y = bounds.y - CROP_PADDING_PT;
    let mut w = bounds.width + CROP_PADDING_PT * 2.0;
    let mut h = bounds.height + CROP_PADDING_PT * 2.0;

    let min_w = MIN_CROP_WIDTH_PT.min(screen_size.width);
    let min_h = MIN_CROP_HEIGHT_PT.min(screen_size.height);
    if w < min_w {
        let extra = (min_w - w) / 2.0;
        x -= extra;
        w = min_w;
    }
    if h < min_h {
        let extra = (min_h - h) / 2.0;
        y -= extra;
        h = min_h;
    }

    // Clamp to the screen, preserving width/height when possible.
    if x < 0.0 {
        x = 0.0;
    }
    if y < 0.0 {
        y = 0.0;
    }
    if x + w > screen_size.width {
        x = (screen_size.width - w).max(0.0);
        w = (screen_size.width - x).min(w);
    }
    if y + h > screen_size.height {
        y = (screen_size.height - h).max(0.0);
        h = (screen_size.height - y).min(h);
    }
    if w < 1.0 || h < 1.0 {
        return None;
    }
    Some(Rect::new(x, y, w, h))
}

/// Renders all `notes` for one screen onto a copy of `raw_png`, including shapes, dashed links
/// between shapes in the same note, and numbered circular badges.
pub fn render_marked_screen(
    raw_png: &[u8],
    screen_size: Size,
    notes: &[ReviewNote],
) -> Result<Vec<u8>, String> {
    let mut pixels = Pixels::from_png(raw_png)?;
    let (sx, sy) = pixel_scales(&pixels, screen_size);
    let scale = sx.min(sy).max(1.0);
    let mut canvas = Canvas::new(&mut pixels, 0.0, 0.0, sx, sy, scale);
    for note in notes {
        canvas.draw_note(note, true);
    }
    Ok(pixels.to_png())
}

/// Crops `raw_png` to `crop_rect` (upright device points) and optionally draws `note`'s shapes
/// onto the crop so vision models see exactly what the note highlights.
pub fn render_note_crop(
    raw_png: &[u8],
    screen_size: Size,
    note: &ReviewNote,
    crop_rect: Rect,
    draw_annotations: bool,
) -> Result<Vec<u8>, String> {
    let source = Pixels::from_png(raw_png)?;
    if source.width == 0 || source.height == 0 {
        return Err("empty PNG screenshot".into());
    }
    let (sx, sy) = pixel_scales(&source, screen_size);
    let px_x = ((crop_rect.x * sx).floor().max(0.0) as u32).min(source.width.saturating_sub(1));
    let px_y = ((crop_rect.y * sy).floor().max(0.0) as u32).min(source.height.saturating_sub(1));
    let px_right = ((crop_rect.x + crop_rect.width) * sx)
        .ceil()
        .clamp(f64::from(px_x + 1), f64::from(source.width)) as u32;
    let px_bottom = ((crop_rect.y + crop_rect.height) * sy)
        .ceil()
        .clamp(f64::from(px_y + 1), f64::from(source.height)) as u32;
    let crop_w = px_right.saturating_sub(px_x).max(1);
    let crop_h = px_bottom.saturating_sub(px_y).max(1);

    let mut rgb = vec![0u8; crop_w as usize * crop_h as usize * 3];
    for row in 0..crop_h as usize {
        let src_start = ((px_y as usize + row) * source.width as usize + px_x as usize) * 3;
        let dst_start = row * crop_w as usize * 3;
        let len = crop_w as usize * 3;
        rgb[dst_start..dst_start + len].copy_from_slice(&source.rgb[src_start..src_start + len]);
    }
    let mut cropped = Pixels {
        width: crop_w,
        height: crop_h,
        rgb,
    };
    if draw_annotations {
        let scale = sx.min(sy).max(1.0);
        let origin_x = f64::from(px_x) / sx;
        let origin_y = f64::from(px_y) / sy;
        let mut canvas = Canvas::new(&mut cropped, origin_x, origin_y, sx, sy, scale);
        canvas.draw_note(note, false);
    }
    Ok(cropped.to_png())
}

fn pixel_scales(pixels: &Pixels, screen_size: Size) -> (f64, f64) {
    let sx = if screen_size.width > 0.0 {
        f64::from(pixels.width) / screen_size.width
    } else {
        1.0
    };
    let sy = if screen_size.height > 0.0 {
        f64::from(pixels.height) / screen_size.height
    } else {
        1.0
    };
    (sx, sy)
}

/// Parses `#RRGGBB` or `#RGB`; falls back to Apple system red.
pub(crate) fn parse_hex_color(hex: &str) -> [u8; 3] {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return [r, g, b];
    }
    if trimmed.len() == 3
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..1], 16),
            u8::from_str_radix(&trimmed[1..2], 16),
            u8::from_str_radix(&trimmed[2..3], 16),
        )
    {
        return [r * 17, g * 17, b * 17];
    }
    [0xFF, 0x3B, 0x30]
}

struct Canvas<'a> {
    pixels: &'a mut Pixels,
    origin_x: f64,
    origin_y: f64,
    sx: f64,
    sy: f64,
    scale: f64,
}

impl<'a> Canvas<'a> {
    fn new(
        pixels: &'a mut Pixels,
        origin_x: f64,
        origin_y: f64,
        sx: f64,
        sy: f64,
        scale: f64,
    ) -> Self {
        Self {
            pixels,
            origin_x,
            origin_y,
            sx,
            sy,
            scale,
        }
    }

    fn px(&self, pt: Point) -> (f64, f64) {
        (
            (pt.x - self.origin_x) * self.sx,
            (pt.y - self.origin_y) * self.sy,
        )
    }

    fn blend(&mut self, x: i32, y: i32, color: [u8; 3], alpha: f64) {
        if x < 0 || y < 0 {
            return;
        }
        let (ux, uy) = (x as u32, y as u32);
        if ux >= self.pixels.width || uy >= self.pixels.height {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let inv = 1.0 - a;
        let idx = (uy as usize * self.pixels.width as usize + ux as usize) * 3;
        for c in 0..3 {
            let dst = f64::from(self.pixels.rgb[idx + c]);
            let src = f64::from(color[c]);
            self.pixels.rgb[idx + c] = (src * a + dst * inv).round().clamp(0.0, 255.0) as u8;
        }
    }

    fn fill_disc(&mut self, cx: f64, cy: f64, radius: f64, color: [u8; 3], alpha: f64) {
        let min_x = (cx - radius - 1.0).floor() as i32;
        let max_x = (cx + radius + 1.0).ceil() as i32;
        let min_y = (cy - radius - 1.0).floor() as i32;
        let max_y = (cy + radius + 1.0).ceil() as i32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let dx = f64::from(x) + 0.5 - cx;
                let dy = f64::from(y) + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let coverage = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, alpha * coverage);
                }
            }
        }
    }

    fn stroke_segment(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, width: f64, color: [u8; 3]) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let length = (dx * dx + dy * dy).sqrt();
        let radius = (width / 2.0).max(0.75);
        let steps = (length / (radius * 0.45).max(0.5)).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            self.fill_disc(x0 + dx * t, y0 + dy * t, radius, color, 1.0);
        }
    }

    fn stroke_dashed_segment(
        &mut self,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        width: f64,
        color: [u8; 3],
    ) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let length = (dx * dx + dy * dy).sqrt();
        if length < 1.0 {
            return;
        }
        let dash = 5.0 * self.scale;
        let gap = 4.0 * self.scale;
        let period = dash + gap;
        let mut pos = 0.0;
        while pos < length {
            let end = (pos + dash).min(length);
            let t0 = pos / length;
            let t1 = end / length;
            self.stroke_segment(
                x0 + dx * t0,
                y0 + dy * t0,
                x0 + dx * t1,
                y0 + dy * t1,
                width,
                color,
            );
            pos += period;
        }
    }

    fn draw_note(&mut self, note: &ReviewNote, draw_badges: bool) {
        let stroke = (2.4 * self.scale).max(1.5);
        // If a note has multiple shapes, draw subtle dashed connectors between consecutive centers.
        let centers: Vec<(f64, f64)> = note
            .shapes
            .iter()
            .filter_map(|s| s.bounds().map(|b| self.px(b.center())))
            .collect();
        if centers.len() > 1 {
            let color = parse_hex_color(note.color());
            for pair in centers.windows(2) {
                self.stroke_dashed_segment(
                    pair[0].0,
                    pair[0].1,
                    pair[1].0,
                    pair[1].1,
                    (1.5 * self.scale).max(1.0),
                    color,
                );
            }
        }

        if note.shapes.is_empty() {
            // Element-only note with no explicit shape: outline the anchored elements.
            let color = parse_hex_color(note.color());
            for element in &note.elements {
                self.draw_rect(element.frame, stroke, color);
                if draw_badges {
                    let (bx, by) = self.px(Point::new(element.frame.x, element.frame.y));
                    self.draw_badge(bx, by, note.number, color);
                }
            }
            return;
        }

        for shape in &note.shapes {
            let color = parse_hex_color(shape.color());
            match shape {
                AnnotationShape::Rect { frame, .. } => {
                    self.draw_rect(*frame, stroke, color);
                }
                AnnotationShape::Arrow { from, to, .. } => {
                    self.draw_arrow(*from, *to, stroke, color);
                }
                AnnotationShape::Freehand { points, .. } => {
                    self.draw_freehand(points, stroke, color);
                }
                AnnotationShape::Text { at, text, .. } => {
                    let label = if text.trim().is_empty() {
                        note.text.trim()
                    } else {
                        text.trim()
                    };
                    self.draw_text_callout(*at, label, stroke, color);
                }
            }
            if draw_badges && let Some(anchor) = shape.anchor_point() {
                let (bx, by) = self.px(anchor);
                self.draw_badge(bx, by, note.number, color);
            }
        }
    }

    fn draw_rect(&mut self, frame: Rect, stroke: f64, color: [u8; 3]) {
        let r = normalize_rect(frame);
        if r.width <= 0.0 || r.height <= 0.0 {
            return;
        }
        let (x0, y0) = self.px(Point::new(r.x, r.y));
        let (x1, y1) = self.px(Point::new(r.x + r.width, r.y + r.height));
        let corner = (5.0 * self.scale).min((x1 - x0) / 4.0).min((y1 - y0) / 4.0);
        if corner < 1.5 {
            self.stroke_segment(x0, y0, x1, y0, stroke, color);
            self.stroke_segment(x1, y0, x1, y1, stroke, color);
            self.stroke_segment(x1, y1, x0, y1, stroke, color);
            self.stroke_segment(x0, y1, x0, y0, stroke, color);
            return;
        }
        // Straight sides.
        self.stroke_segment(x0 + corner, y0, x1 - corner, y0, stroke, color);
        self.stroke_segment(x1, y0 + corner, x1, y1 - corner, stroke, color);
        self.stroke_segment(x1 - corner, y1, x0 + corner, y1, stroke, color);
        self.stroke_segment(x0, y1 - corner, x0, y0 + corner, stroke, color);
        // Rounded corners.
        let corners = [
            (
                x0 + corner,
                y0 + corner,
                std::f64::consts::PI,
                1.5 * std::f64::consts::PI,
            ),
            (
                x1 - corner,
                y0 + corner,
                1.5 * std::f64::consts::PI,
                2.0 * std::f64::consts::PI,
            ),
            (x1 - corner, y1 - corner, 0.0, 0.5 * std::f64::consts::PI),
            (
                x0 + corner,
                y1 - corner,
                0.5 * std::f64::consts::PI,
                std::f64::consts::PI,
            ),
        ];
        for (cx, cy, start, end) in corners {
            let steps = 8;
            let mut prev = (cx + corner * start.cos(), cy + corner * start.sin());
            for i in 1..=steps {
                let a = start + (end - start) * (i as f64 / steps as f64);
                let next = (cx + corner * a.cos(), cy + corner * a.sin());
                self.stroke_segment(prev.0, prev.1, next.0, next.1, stroke, color);
                prev = next;
            }
        }
    }

    fn draw_arrow(&mut self, from: Point, to: Point, stroke: f64, color: [u8; 3]) {
        let (x0, y0) = self.px(from);
        let (x1, y1) = self.px(to);
        self.stroke_segment(x0, y0, x1, y1, stroke, color);
        let angle = (y1 - y0).atan2(x1 - x0);
        let head = (12.0 * self.scale).max(6.0);
        let spread = 0.5;
        let lx = x1 - head * (angle - spread).cos();
        let ly = y1 - head * (angle - spread).sin();
        let rx = x1 - head * (angle + spread).cos();
        let ry = y1 - head * (angle + spread).sin();
        self.stroke_segment(x1, y1, lx, ly, stroke, color);
        self.stroke_segment(x1, y1, rx, ry, stroke, color);
    }

    fn draw_freehand(&mut self, points: &[Point], stroke: f64, color: [u8; 3]) {
        if points.len() == 1 {
            let (x, y) = self.px(points[0]);
            self.fill_disc(x, y, stroke / 2.0, color, 1.0);
            return;
        }
        for pair in points.windows(2) {
            let (x0, y0) = self.px(pair[0]);
            let (x1, y1) = self.px(pair[1]);
            self.stroke_segment(x0, y0, x1, y1, stroke, color);
        }
    }

    fn draw_text_callout(&mut self, at: Point, text: &str, stroke: f64, color: [u8; 3]) {
        let (x, y) = self.px(at);
        let unit = (1.6 * self.scale).max(1.0);
        let glyph_w = 5.0 * unit;
        let glyph_h = 7.0 * unit;
        let gap = 1.2 * unit;
        let pad_x = (9.0 * self.scale).max(5.0);
        let pad_y = (6.0 * self.scale).max(4.0);

        let cleaned: String = text.chars().filter(|c| !c.is_control()).take(28).collect();
        let display = if cleaned.is_empty() {
            "NOTE"
        } else {
            cleaned.as_str()
        };
        let char_count = display.chars().count().max(1) as f64;
        let text_w = char_count * glyph_w + (char_count - 1.0) * gap;
        let box_w = (text_w + pad_x * 2.0 + 4.0 * self.scale)
            .min((f64::from(self.pixels.width) - 12.0).max(24.0));
        let box_h = (glyph_h + pad_y * 2.0).max(20.0 * self.scale);

        let margin = (6.0 * self.scale).max(3.0);
        let max_x = f64::from(self.pixels.width) - box_w - margin;
        let max_y = f64::from(self.pixels.height) - box_h - margin;
        let ox = if max_x >= margin {
            x.clamp(margin, max_x)
        } else {
            0.0
        };
        let oy = if max_y >= margin {
            y.clamp(margin, max_y)
        } else {
            0.0
        };

        // Dark translucent callout fill + crisp colored border.
        let x0 = ox.floor() as i32;
        let y0 = oy.floor() as i32;
        let x1 = (ox + box_w).ceil() as i32;
        let y1 = (oy + box_h).ceil() as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend(px, py, [20, 22, 28], 0.88);
            }
        }
        let border = (stroke * 0.75).max(1.2);
        self.stroke_segment(ox, oy, ox + box_w, oy, border, color);
        self.stroke_segment(ox + box_w, oy, ox + box_w, oy + box_h, border, color);
        self.stroke_segment(ox + box_w, oy + box_h, ox, oy + box_h, border, color);
        self.stroke_segment(ox, oy + box_h, ox, oy, border, color);

        // Draw crisp 5x7 ASCII glyphs inside the callout box.
        let start_x = ox + pad_x + 3.0 * self.scale;
        let start_y = oy + (box_h - glyph_h) * 0.5;
        for (idx, ch) in display.chars().enumerate() {
            let gx = start_x + idx as f64 * (glyph_w + gap);
            if gx + glyph_w > ox + box_w - pad_x * 0.5 {
                break;
            }
            if let Some(bitmap) = ascii_glyph_bitmap(ch) {
                for (row, bits) in bitmap.iter().enumerate() {
                    for col in 0..5 {
                        if (bits >> (4 - col)) & 1 == 1 {
                            let px0 = (gx + col as f64 * unit).floor() as i32;
                            let px1 = (gx + (col + 1) as f64 * unit).ceil() as i32;
                            let py0 = (start_y + row as f64 * unit).floor() as i32;
                            let py1 = (start_y + (row + 1) as f64 * unit).ceil() as i32;
                            for py in py0..py1 {
                                for px in px0..px1 {
                                    self.blend(px, py, [255, 255, 255], 1.0);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn draw_badge(&mut self, x: f64, y: f64, number: u32, color: [u8; 3]) {
        let radius = (9.5 * self.scale).max(6.0);
        let border = (1.6 * self.scale).max(1.0);
        let margin = radius + border;
        let max_x = f64::from(self.pixels.width) - margin;
        let max_y = f64::from(self.pixels.height) - margin;
        let cx = if max_x >= margin {
            x.clamp(margin, max_x)
        } else {
            f64::from(self.pixels.width) * 0.5
        };
        let cy = if max_y >= margin {
            y.clamp(margin, max_y)
        } else {
            f64::from(self.pixels.height) * 0.5
        };
        self.fill_disc(cx, cy, radius + border, [255, 255, 255], 1.0);
        self.fill_disc(cx, cy, radius, color, 1.0);

        let digits = number.to_string();
        let glyph_w = 5.0;
        let glyph_h = 7.0;
        let gap = 1.0;
        let total_units =
            digits.len() as f64 * glyph_w + (digits.len().saturating_sub(1)) as f64 * gap;
        let unit = ((radius * 1.15) / total_units.max(glyph_h)).max(1.0);
        let start_x = cx - (total_units * unit) / 2.0;
        let start_y = cy - (glyph_h * unit) / 2.0;
        for (idx, ch) in digits.chars().enumerate() {
            if let Some(bitmap) = digit_bitmap(ch) {
                let gx = start_x + idx as f64 * (glyph_w + gap) * unit;
                for (row, bits) in bitmap.iter().enumerate() {
                    for col in 0..5 {
                        if (bits >> (4 - col)) & 1 == 1 {
                            let px0 = (gx + col as f64 * unit).floor() as i32;
                            let px1 = (gx + (col + 1) as f64 * unit).ceil() as i32;
                            let py0 = (start_y + row as f64 * unit).floor() as i32;
                            let py1 = (start_y + (row + 1) as f64 * unit).ceil() as i32;
                            for py in py0..py1 {
                                for px in px0..px1 {
                                    self.blend(px, py, [255, 255, 255], 1.0);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Compact 5×7 bitmap font for badge digits and ASCII text callouts.
fn ascii_glyph_bitmap(ch: char) -> Option<[u8; 7]> {
    if let Some(d) = digit_bitmap(ch) {
        return Some(d);
    }
    Some(match ch.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        ' ' => [0; 7],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        '!' => [
            0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100,
        ],
        '?' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100,
        ],
        ':' => [
            0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000,
        ],
        '#' => [
            0b01010, 0b11111, 0b01010, 0b01010, 0b11111, 0b01010, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b10000, 0b00000,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        _ => return None,
    })
}

/// Compact 5×7 bitmap font for badge digits `0`..`9`.
fn digit_bitmap(ch: char) -> Option<[u8; 7]> {
    Some(match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::model::{ElementAnchor, NoteKind, NoteStatus};

    fn solid_png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for _ in 0..(width as usize * height as usize) {
            rgb.extend_from_slice(&color);
        }
        Pixels { width, height, rgb }.to_png()
    }

    fn sample_note(number: u32) -> ReviewNote {
        ReviewNote {
            number,
            screen_index: 1,
            kind: NoteKind::Change,
            text: "Move price onto button".into(),
            shapes: vec![AnnotationShape::Rect {
                frame: Rect::new(20.0, 40.0, 60.0, 24.0),
                color: "#ff3b30".into(),
            }],
            elements: vec![ElementAnchor {
                reference: Some("@e9".into()),
                role: "Button".into(),
                label: Some("Reserve".into()),
                value: None,
                identifier: Some("reserve".into()),
                enabled: true,
                frame: Rect::new(20.0, 40.0, 60.0, 24.0),
            }],
            linked_notes: vec![],
            network: vec![],
            crop_rect: None,
            crop_file: None,
            status: NoteStatus::Open,
            resolution: None,
        }
    }

    #[test]
    fn renders_marked_screen_and_note_crop_as_valid_pngs() {
        let raw = solid_png(200, 400, [20, 20, 24]);
        let size = Size::new(100.0, 200.0);
        let note = sample_note(1);
        let crop_rect = compute_crop_rect(&note, size).unwrap();
        assert!(crop_rect.width >= 80.0);
        assert!(crop_rect.height >= 56.0);

        let marked = render_marked_screen(&raw, size, std::slice::from_ref(&note)).unwrap();
        let decoded = Pixels::from_png(&marked).unwrap();
        assert_eq!((decoded.width, decoded.height), (200, 400));
        // Red stroke was drawn along the rectangle's top edge.
        let has_red = decoded
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .any(|px| px[0] > 200 && px[1] < 100 && px[2] < 100);
        assert!(has_red);

        let crop = render_note_crop(&raw, size, &note, crop_rect, true).unwrap();
        let crop_pixels = Pixels::from_png(&crop).unwrap();
        assert!(crop_pixels.width < 200 || crop_pixels.height < 400);
        assert!(
            crop_pixels
                .rgb
                .as_chunks::<3>()
                .0
                .iter()
                .any(|px| px[0] > 200)
        );

        let clean_after = render_note_crop(&raw, size, &note, crop_rect, false).unwrap();
        let clean_pixels = Pixels::from_png(&clean_after).unwrap();
        assert_eq!(
            (clean_pixels.width, clean_pixels.height),
            (crop_pixels.width, crop_pixels.height)
        );
        assert!(
            clean_pixels
                .rgb
                .as_chunks::<3>()
                .0
                .iter()
                .all(|px| *px == [20, 20, 24])
        );

        let text_note = ReviewNote {
            number: 2,
            screen_index: 1,
            kind: NoteKind::Change,
            text: "Move higher".into(),
            shapes: vec![AnnotationShape::Text {
                at: Point { x: 20.0, y: 80.0 },
                text: "Move higher".into(),
                color: "#0a84ff".into(),
            }],
            elements: vec![],
            linked_notes: vec![],
            network: vec![],
            crop_rect: None,
            crop_file: None,
            status: NoteStatus::Open,
            resolution: None,
        };
        let text_png = render_marked_screen(&raw, size, &[text_note]).unwrap();
        let text_pixels = Pixels::from_png(&text_png).unwrap();
        assert!(
            text_pixels
                .rgb
                .as_chunks::<3>()
                .0
                .contains(&[255, 255, 255])
        );
    }
}
