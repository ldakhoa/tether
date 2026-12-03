//! Mapping between what the person sees and touches and the device's native display space.
//!
//! The video always arrives in the device's native (portrait) orientation. The client shows it
//! turned upright for the current [`Orientation`], aspect-fitted into its view, and sends touches
//! back as normalised native coordinates (0…1, origin top-left).

use crate::messages::Orientation;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Orientation {
    pub fn is_landscape(self) -> bool {
        matches!(
            self,
            Orientation::LandscapeLeft | Orientation::LandscapeRight
        )
    }

    /// Clockwise quarter turns that make the native picture upright.
    pub fn quarter_turns_to_upright(self) -> u8 {
        match self {
            Orientation::Portrait => 0,
            Orientation::LandscapeRight => 1,
            Orientation::PortraitUpsideDown => 2,
            Orientation::LandscapeLeft => 3,
        }
    }

    /// The orientation after turning the device a quarter turn counter-clockwise.
    pub fn rotated_left(self) -> Orientation {
        match self {
            Orientation::Portrait => Orientation::LandscapeLeft,
            Orientation::LandscapeLeft => Orientation::PortraitUpsideDown,
            Orientation::PortraitUpsideDown => Orientation::LandscapeRight,
            Orientation::LandscapeRight => Orientation::Portrait,
        }
    }

    /// The orientation after turning the device a quarter turn clockwise.
    pub fn rotated_right(self) -> Orientation {
        match self {
            Orientation::Portrait => Orientation::LandscapeRight,
            Orientation::LandscapeRight => Orientation::PortraitUpsideDown,
            Orientation::PortraitUpsideDown => Orientation::LandscapeLeft,
            Orientation::LandscapeLeft => Orientation::Portrait,
        }
    }
}

/// Size of the upright picture of a native picture of `native` size.
pub fn upright_size(native: Size, orientation: Orientation) -> Size {
    if orientation.is_landscape() {
        Size {
            width: native.height,
            height: native.width,
        }
    } else {
        native
    }
}

/// The normalised native point under a normalised point of the upright picture.
pub fn upright_to_native(upright: Point, orientation: Orientation) -> Point {
    let Point { x, y } = upright;
    match orientation {
        Orientation::Portrait => Point { x, y },
        Orientation::LandscapeRight => Point { x: y, y: 1.0 - x },
        Orientation::PortraitUpsideDown => Point {
            x: 1.0 - x,
            y: 1.0 - y,
        },
        Orientation::LandscapeLeft => Point { x: 1.0 - y, y: x },
    }
}

/// Where a normalised native point appears in the upright picture. Inverse of [`upright_to_native`].
pub fn native_to_upright(native: Point, orientation: Orientation) -> Point {
    let Point { x, y } = native;
    match orientation {
        Orientation::Portrait => Point { x, y },
        Orientation::LandscapeRight => Point { x: 1.0 - y, y: x },
        Orientation::PortraitUpsideDown => Point {
            x: 1.0 - x,
            y: 1.0 - y,
        },
        Orientation::LandscapeLeft => Point { x: y, y: 1.0 - x },
    }
}

/// The largest rectangle of `content`'s aspect ratio centred in `container`.
pub fn aspect_fit(content: Size, container: Size) -> Rect {
    if content.width <= 0.0
        || content.height <= 0.0
        || container.width <= 0.0
        || container.height <= 0.0
    {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    let scale = (container.width / content.width).min(container.height / content.height);
    let width = content.width * scale;
    let height = content.height * scale;
    Rect {
        x: (container.width - width) / 2.0,
        y: (container.height - height) / 2.0,
        width,
        height,
    }
}

/// Turns a point in a view that shows the device upright and aspect-fitted into normalised
/// native coordinates. Points outside the picture are clamped to its edge, so a finger that
/// slides off the screen keeps tracking along the border, as on a real device.
pub fn view_to_native(
    point: Point,
    view: Size,
    native: Size,
    orientation: Orientation,
) -> Option<Point> {
    let picture = aspect_fit(upright_size(native, orientation), view);
    if picture.width <= 0.0 || picture.height <= 0.0 {
        return None;
    }
    let upright = Point {
        x: ((point.x - picture.x) / picture.width).clamp(0.0, 1.0),
        y: ((point.y - picture.y) / picture.height).clamp(0.0, 1.0),
    };
    Some(upright_to_native(upright, orientation))
}

/// True when `point` in the view falls on the picture itself (not the letterbox around it).
pub fn view_point_is_on_picture(
    point: Point,
    view: Size,
    native: Size,
    orientation: Orientation,
) -> bool {
    let picture = aspect_fit(upright_size(native, orientation), view);
    point.x >= picture.x
        && point.y >= picture.y
        && point.x <= picture.x + picture.width
        && point.y <= picture.y + picture.height
        && picture.width > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Orientation; 4] = [
        Orientation::Portrait,
        Orientation::LandscapeLeft,
        Orientation::PortraitUpsideDown,
        Orientation::LandscapeRight,
    ];

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
    }

    #[test]
    fn mapping_round_trips_in_every_orientation() {
        for orientation in ALL {
            for (x, y) in [(0.1, 0.2), (0.9, 0.05), (0.5, 0.5), (0.0, 1.0)] {
                let p = Point { x, y };
                assert!(close(
                    native_to_upright(upright_to_native(p, orientation), orientation),
                    p
                ));
            }
        }
    }

    /// Same expectations as `DeviceOrientation.nativePoint(for:in:)` in TetherCore, normalised.
    #[test]
    fn matches_tether_core_orientation_math() {
        // A 400x800 native display. Upright landscapeRight picture is 800x400.
        let native = Size {
            width: 400.0,
            height: 800.0,
        };
        let upright_pixel = Point { x: 600.0, y: 100.0 };
        let upright = upright_size(native, Orientation::LandscapeRight);
        let normalised = Point {
            x: upright_pixel.x / upright.width,
            y: upright_pixel.y / upright.height,
        };
        let mapped = upright_to_native(normalised, Orientation::LandscapeRight);
        // TetherCore: CGPoint(x: upright.y, y: nativeSize.height - upright.x) = (100, 200)
        assert!(close(
            Point {
                x: mapped.x * native.width,
                y: mapped.y * native.height
            },
            Point { x: 100.0, y: 200.0 }
        ));

        let mapped = upright_to_native(
            Point {
                x: 600.0 / 800.0,
                y: 100.0 / 400.0,
            },
            Orientation::LandscapeLeft,
        );
        // TetherCore: CGPoint(x: nativeSize.width - upright.y, y: upright.x) = (300, 600)
        assert!(close(
            Point {
                x: mapped.x * native.width,
                y: mapped.y * native.height
            },
            Point { x: 300.0, y: 600.0 }
        ));
    }

    #[test]
    fn rotations_compose() {
        for orientation in ALL {
            assert_eq!(orientation.rotated_left().rotated_right(), orientation);
            assert_eq!(
                orientation
                    .rotated_left()
                    .rotated_left()
                    .rotated_left()
                    .rotated_left(),
                orientation
            );
        }
        assert_eq!(
            Orientation::Portrait.rotated_right(),
            Orientation::LandscapeRight
        );
    }

    #[test]
    fn view_points_map_through_the_letterbox() {
        // A 100x200 device shown in a 300x300 view: the picture is 150x300 at x 75.
        let native = Size {
            width: 100.0,
            height: 200.0,
        };
        let view = Size {
            width: 300.0,
            height: 300.0,
        };
        let fit = aspect_fit(native, view);
        assert_eq!(
            fit,
            Rect {
                x: 75.0,
                y: 0.0,
                width: 150.0,
                height: 300.0
            }
        );
        let centre = view_to_native(
            Point { x: 150.0, y: 150.0 },
            view,
            native,
            Orientation::Portrait,
        )
        .unwrap();
        assert!(close(centre, Point { x: 0.5, y: 0.5 }));
        let clamped = view_to_native(
            Point { x: 10.0, y: 10.0 },
            view,
            native,
            Orientation::Portrait,
        )
        .unwrap();
        assert!(close(
            clamped,
            Point {
                x: 0.0,
                y: 10.0 / 300.0
            }
        ));
        assert!(!view_point_is_on_picture(
            Point { x: 10.0, y: 10.0 },
            view,
            native,
            Orientation::Portrait
        ));
        assert!(view_point_is_on_picture(
            Point { x: 100.0, y: 10.0 },
            view,
            native,
            Orientation::Portrait
        ));
        assert_eq!(
            view_to_native(
                Point { x: 1.0, y: 1.0 },
                Size {
                    width: 0.0,
                    height: 0.0
                },
                native,
                Orientation::Portrait
            ),
            None
        );
    }
}
