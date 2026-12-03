//! How a device is held, and the mapping between the display's native space and the upright
//! picture a person or an agent sees. A port of `TetherCore`'s `DeviceOrientation`.
//!
//! The framebuffer, touches and UI element frames always stay in the display's native
//! (portrait) space. The tool layer shows agents the upright picture and maps their points back.

use crate::model::{Point, Rect, Size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DeviceOrientation {
    #[default]
    Portrait,
    /// Turned a quarter turn counter-clockwise: the device's top edge points left.
    LandscapeLeft,
    PortraitUpsideDown,
    /// Turned a quarter turn clockwise: the device's top edge points right.
    LandscapeRight,
}

impl DeviceOrientation {
    pub const ALL: [Self; 4] = [
        Self::Portrait,
        Self::LandscapeLeft,
        Self::PortraitUpsideDown,
        Self::LandscapeRight,
    ];

    /// The Swift raw value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::LandscapeLeft => "landscapeLeft",
            Self::PortraitUpsideDown => "portraitUpsideDown",
            Self::LandscapeRight => "landscapeRight",
        }
    }

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::LandscapeLeft | Self::LandscapeRight)
    }

    /// The orientation after turning the device a quarter turn counter-clockwise.
    pub fn rotated_left(self) -> Self {
        match self {
            Self::Portrait => Self::LandscapeLeft,
            Self::LandscapeLeft => Self::PortraitUpsideDown,
            Self::PortraitUpsideDown => Self::LandscapeRight,
            Self::LandscapeRight => Self::Portrait,
        }
    }

    /// The orientation after turning the device a quarter turn clockwise.
    pub fn rotated_right(self) -> Self {
        match self {
            Self::Portrait => Self::LandscapeRight,
            Self::LandscapeRight => Self::PortraitUpsideDown,
            Self::PortraitUpsideDown => Self::LandscapeLeft,
            Self::LandscapeLeft => Self::Portrait,
        }
    }

    /// Clockwise quarter turns that make the native picture upright for someone looking at the
    /// device in this orientation.
    pub fn quarter_turns_to_upright(self) -> u8 {
        match self {
            Self::Portrait => 0,
            Self::LandscapeRight => 1,
            Self::PortraitUpsideDown => 2,
            Self::LandscapeLeft => 3,
        }
    }

    /// Size of the upright picture for a display whose native size is `native`.
    pub fn upright_size(self, native: Size) -> Size {
        if self.is_landscape() {
            Size::new(native.height, native.width)
        } else {
            native
        }
    }

    /// Where a native point appears in the upright picture. Origins are top-left.
    pub fn upright_point(self, p: Point, native: Size) -> Point {
        match self {
            Self::Portrait => p,
            Self::LandscapeRight => Point::new(native.height - p.y, p.x),
            Self::PortraitUpsideDown => Point::new(native.width - p.x, native.height - p.y),
            Self::LandscapeLeft => Point::new(p.y, native.width - p.x),
        }
    }

    /// The native point under a point of the upright picture. Inverse of `upright_point`.
    pub fn native_point(self, p: Point, native: Size) -> Point {
        match self {
            Self::Portrait => p,
            Self::LandscapeRight => Point::new(p.y, native.height - p.x),
            Self::PortraitUpsideDown => Point::new(native.width - p.x, native.height - p.y),
            Self::LandscapeLeft => Point::new(native.width - p.y, p.x),
        }
    }

    /// Where a native rectangle appears in the upright picture.
    pub fn upright_rect(self, r: Rect, native: Size) -> Rect {
        let a = self.upright_point(Point::new(r.x, r.y), native);
        let b = self.upright_point(Point::new(r.x + r.width, r.y + r.height), native);
        Rect::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::DeviceOrientation as O;
    use super::*;

    const NATIVE: Size = Size::new(400.0, 800.0);

    #[test]
    fn upright_size_swaps_only_in_landscape() {
        assert_eq!(O::Portrait.upright_size(NATIVE), NATIVE);
        assert_eq!(O::PortraitUpsideDown.upright_size(NATIVE), NATIVE);
        assert_eq!(
            O::LandscapeLeft.upright_size(NATIVE),
            Size::new(800.0, 400.0)
        );
        assert_eq!(
            O::LandscapeRight.upright_size(NATIVE),
            Size::new(800.0, 400.0)
        );
    }

    #[test]
    fn the_native_top_left_corner_lands_where_the_device_corner_is() {
        let corner = Point::new(0.0, 0.0);
        assert_eq!(
            O::Portrait.upright_point(corner, NATIVE),
            Point::new(0.0, 0.0)
        );
        assert_eq!(
            O::LandscapeLeft.upright_point(corner, NATIVE),
            Point::new(0.0, 400.0)
        );
        assert_eq!(
            O::PortraitUpsideDown.upright_point(corner, NATIVE),
            Point::new(400.0, 800.0)
        );
        assert_eq!(
            O::LandscapeRight.upright_point(corner, NATIVE),
            Point::new(800.0, 0.0)
        );
    }

    #[test]
    fn native_and_upright_points_round_trip() {
        for orientation in O::ALL {
            for point in [
                Point::new(0.0, 0.0),
                Point::new(37.0, 512.0),
                Point::new(400.0, 800.0),
            ] {
                let upright = orientation.upright_point(point, NATIVE);
                let size = orientation.upright_size(NATIVE);
                assert!(
                    (0.0..=size.width).contains(&upright.x)
                        && (0.0..=size.height).contains(&upright.y)
                );
                assert_eq!(
                    orientation.native_point(upright, NATIVE),
                    point,
                    "{orientation:?}"
                );
            }
        }
    }

    #[test]
    fn rectangles_keep_their_area_and_stay_inside() {
        let rect = Rect::new(20.0, 100.0, 60.0, 30.0);
        for orientation in O::ALL {
            let upright = orientation.upright_rect(rect, NATIVE);
            assert_eq!(upright.width * upright.height, rect.width * rect.height);
            let size = orientation.upright_size(NATIVE);
            assert!(upright.x >= 0.0 && upright.y >= 0.0);
            assert!(
                upright.x + upright.width <= size.width
                    && upright.y + upright.height <= size.height
            );
            assert_eq!(upright.width == rect.width, !orientation.is_landscape());
        }
    }

    #[test]
    fn four_quarter_turns_come_back_around() {
        for start in O::ALL {
            assert_eq!(
                start
                    .rotated_left()
                    .rotated_left()
                    .rotated_left()
                    .rotated_left(),
                start
            );
            assert_eq!(start.rotated_left().rotated_right(), start);
            assert_eq!(
                start.rotated_right().quarter_turns_to_upright(),
                (start.quarter_turns_to_upright() + 1) % 4
            );
        }
        assert_eq!(O::Portrait.rotated_left(), O::LandscapeLeft);
    }
}
