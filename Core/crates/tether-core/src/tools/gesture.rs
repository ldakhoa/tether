//! Scripted touches in upright display points. Each frame updates both fingers together.

use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::args::Args;
use super::exec::screen_size;
use super::session::unless_cancelled;
use super::timeline::{self, Frame, MAX_MS};
use super::{ToolFailure, ToolOutput};
use crate::device::{DeviceSession, MOVE_INTERVAL, pause_until};
use crate::model::{Capabilities, DeviceResult, Point, Rect, Size, TouchPhase, TouchPoint};
use crate::ui::format;

const KINDS: [&str; 6] = ["rotate", "pan", "transform", "tap", "swipe", "path"];
const MAX_SAMPLES: usize = 1024;
const MAX_DEGREES: f64 = 1440.0;

pub(super) fn properties() -> Map<String, Value> {
    let coordinate = json!({"type": "number", "minimum": 0});
    Map::from_iter([
        (
            "kind".into(),
            json!({"type": "string", "enum": KINDS,
            "description": "rotate uses degrees, pan uses dx and/or dy, transform combines these with scale. tap and swipe use two fingers. path uses only samples."}),
        ),
        (
            "x".into(),
            json!({"type": "number", "minimum": 0, "description": "Starting centre with y. Defaults to screen centre."}),
        ),
        (
            "y".into(),
            json!({"type": "number", "minimum": 0, "description": "Starting centre with x."}),
        ),
        (
            "radius".into(),
            json!({"type": "number", "exclusiveMinimum": 0, "description": "Initial distance in points from each finger to the centre. Starts horizontally. Defaults to at most 40 points, reduced to fit."}),
        ),
        (
            "degrees".into(),
            json!({"type": "number", "minimum": -MAX_DEGREES, "maximum": MAX_DEGREES, "description": "Clockwise rotation in degrees. Negative turns anticlockwise."}),
        ),
        (
            "dx".into(),
            json!({"type": "number", "description": "Horizontal travel in points. Positive goes right."}),
        ),
        (
            "dy".into(),
            json!({"type": "number", "description": "Vertical travel in points. Positive goes down."}),
        ),
        (
            "scale".into(),
            json!({"type": "number", "minimum": 0.1, "maximum": 10, "description": "Final finger separation divided by initial separation. Default 1."}),
        ),
        (
            "duration_ms".into(),
            json!({"type": "integer", "minimum": 1, "maximum": MAX_MS,
            "description": "Default 60 ms for tap, 300 ms for swipe, 500 ms otherwise. Omit for path."}),
        ),
        (
            "samples".into(),
            json!({
                "type": "array", "minItems": 2, "maxItems": MAX_SAMPLES,
                "description": "One or two positions per sample, in the same finger order throughout. Repeat positions to hold still.",
                "items": {"type": "object", "required": ["at_ms", "points"], "properties": {
                    "at_ms": timeline::time_schema(),
                    "points": {"type": "array", "minItems": 1, "maxItems": 2, "items": {
                        "type": "object", "required": ["x", "y"], "properties": {"x": coordinate, "y": coordinate}
                    }}
                }}
            }),
        ),
    ])
}

type Sample = Frame<Vec<Point>>;

#[derive(Debug, Clone, PartialEq)]
pub struct Gesture(Input);

#[derive(Debug, Clone, PartialEq)]
enum Input {
    Path(Vec<Sample>),
    Generated(Transform),
}

#[derive(Debug, Clone, PartialEq)]
struct Transform {
    kind: &'static str,
    center: Option<Point>,
    delta: Point,
    radius: Option<f64>,
    degrees: f64,
    scale: f64,
    duration: Duration,
}

impl Gesture {
    pub(super) fn parse(args: &Args) -> Result<Self, ToolFailure> {
        let kind = args
            .choice("kind", &KINDS)?
            .ok_or_else(|| args.required_error("kind"))?;
        for (key, allowed) in [
            ("samples", kind == "path"),
            ("duration_ms", kind != "path"),
            ("radius", kind != "path"),
            ("x", !matches!(kind, "path" | "swipe")),
            ("y", !matches!(kind, "path" | "swipe")),
            ("degrees", matches!(kind, "rotate" | "transform")),
            ("dx", matches!(kind, "pan" | "transform")),
            ("dy", matches!(kind, "pan" | "transform")),
            ("scale", kind == "transform"),
            ("from_x", kind == "swipe"),
            ("from_y", kind == "swipe"),
            ("to_x", kind == "swipe"),
            ("to_y", kind == "swipe"),
        ] {
            if !allowed && args.has(key) {
                return Err(ToolFailure::Invalid(format!(
                    "gesture: {kind} does not take \"{key}\"."
                )));
            }
        }
        if kind == "path" {
            let mut count = None;
            let path = timeline::parse(args, "samples", MAX_SAMPLES, |entry| {
                let points = entry
                    .points("points", 1, 2)?
                    .ok_or_else(|| entry.required_error("points"))?;
                if count.is_some_and(|n| points.len() != n) {
                    return Err(
                        entry.invalid("points", "the same number of fingers in every sample")
                    );
                }
                count = Some(points.len());
                Ok(points)
            })?;
            return Ok(Self(Input::Path(path)));
        }

        let (center, delta) = if kind == "swipe" {
            let from = Point::new(
                args.required_number("from_x")?,
                args.required_number("from_y")?,
            );
            let delta = Point::new(
                args.required_number("to_x")? - from.x,
                args.required_number("to_y")? - from.y,
            );
            (Some(from), delta)
        } else {
            let center = match (args.number("x")?, args.number("y")?) {
                (Some(x), Some(y)) => Some(Point::new(x, y)),
                (None, None) => None,
                _ => {
                    return Err(ToolFailure::Invalid(
                        "gesture: x and y must be given together.".into(),
                    ));
                }
            };
            (
                center,
                Point::new(
                    args.number("dx")?.unwrap_or(0.0),
                    args.number("dy")?.unwrap_or(0.0),
                ),
            )
        };
        let degrees = args.number("degrees")?.unwrap_or(0.0);
        if degrees.abs() > MAX_DEGREES || (kind == "rotate" && degrees == 0.0) {
            return Err(args.invalid("degrees", "a nonzero angle from -1440 to 1440"));
        }
        let scale = args.number("scale")?.unwrap_or(1.0);
        if !(0.1..=10.0).contains(&scale) {
            return Err(args.invalid("scale", "from 0.1 to 10"));
        }
        let radius = args.number("radius")?;
        if radius.is_some_and(|r| r <= 0.0) {
            return Err(args.invalid("radius", "positive"));
        }
        if kind != "tap" && delta == Point::default() && degrees == 0.0 && scale == 1.0 {
            return Err(ToolFailure::Invalid(format!(
                "gesture: {kind} needs a change of position, angle or scale."
            )));
        }
        let default = match kind {
            "tap" => 60,
            "swipe" => 300,
            _ => 500,
        };
        let duration =
            Duration::from_millis(args.int("duration_ms", 1, MAX_MS)?.unwrap_or(default) as u64);
        Ok(Self(Input::Generated(Transform {
            kind,
            center,
            delta,
            radius,
            degrees,
            scale,
            duration,
        })))
    }

    pub(super) fn summary(&self) -> String {
        match &self.0 {
            Input::Path(samples) => format!(
                "{}-finger path, {} samples",
                samples[0].value.len(),
                samples.len()
            ),
            Input::Generated(t) => format!("Two-finger {}", t.kind),
        }
    }

    pub(super) async fn run(
        &self,
        session: &dyn DeviceSession,
        before_input: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    ) -> Result<ToolOutput, ToolFailure> {
        let caps = session.capabilities();
        let single = matches!(&self.0, Input::Path(samples) if samples[0].value.len() == 1);
        if !caps.contains(Capabilities::TOUCH) {
            return Err(ToolFailure::Failed(
                "This device does not support touch input.".into(),
            ));
        }
        if !single && !caps.contains(Capabilities::MULTI_TOUCH) {
            return Err(ToolFailure::Failed(
                "This device does not support multi-touch input.".into(),
            ));
        }
        let size = unless_cancelled(screen_size(session)).await??;
        let generated;
        let samples = match &self.0 {
            Input::Path(samples) => samples,
            Input::Generated(t) => {
                generated = t.samples(size);
                &generated
            }
        };
        let screen = Rect::new(0.0, 0.0, size.width, size.height);
        for sample in samples {
            for point in &sample.value {
                if !screen.contains(*point) {
                    return Err(ToolFailure::Invalid(format!(
                        "gesture: {} at {} ms is outside the upright {} point display.",
                        format::point(*point),
                        sample.at.as_millis(),
                        format::size(size)
                    )));
                }
            }
            if sample.value.len() == 2 && sample.value[0] == sample.value[1] {
                return Err(ToolFailure::Invalid("gesture: the two fingers need distinct positions. Check the centre and radius.".into()));
            }
        }
        // A device without a display stream had to read the tree for its size.
        before_input().await?;
        play(session, samples).await?;
        Ok(ToolOutput::text(format!(
            "{} completed ({} ms).",
            self.summary(),
            samples.last().unwrap().at.as_millis()
        )))
    }
}

impl Transform {
    fn samples(&self, size: Size) -> Vec<Sample> {
        let center = self
            .center
            .unwrap_or(Point::new(size.width / 2.0, size.height / 2.0));
        let radius = self.radius.unwrap_or_else(|| {
            // Leave room for both endpoints and the full arc when the fingers turn.
            let end = Point::new(center.x + self.delta.x, center.y + self.delta.y);
            let mut room = center.x.min(end.x).min(size.width - center.x.max(end.x));
            if self.degrees != 0.0 {
                room = room
                    .min(center.y.min(end.y))
                    .min(size.height - center.y.max(end.y));
            }
            (0.9 * room.max(0.0) / self.scale.max(1.0)).min(40.0)
        });
        let steps = if self.kind == "tap" {
            1
        } else {
            // Keep an arc even on a fast full rotation whose endpoints coincide.
            let by_time = self
                .duration
                .as_millis()
                .div_ceil(MOVE_INTERVAL.as_millis()) as u32;
            by_time
                .max((self.degrees.abs() / 15.0).ceil() as u32)
                .max(2)
        };
        (0..=steps)
            .map(|step| {
                let t = f64::from(step) / f64::from(steps);
                let (sin, cos) = (self.degrees * t).to_radians().sin_cos();
                let r = radius * (1.0 + (self.scale - 1.0) * t);
                let point = |sign: f64| {
                    Point::new(
                        center.x + self.delta.x * t + sign * r * cos,
                        center.y + self.delta.y * t + sign * r * sin,
                    )
                };
                Frame {
                    at: self.duration.mul_f64(t),
                    value: vec![point(-1.0), point(1.0)],
                }
            })
            .collect()
    }
}

async fn send(
    session: &dyn DeviceSession,
    points: &[Point],
    phase: TouchPhase,
) -> DeviceResult<()> {
    let touches: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(i, point)| TouchPoint::new(i as u8, phase, *point))
        .collect();
    session.send_touches(&touches).await
}

async fn play(session: &dyn DeviceSession, samples: &[Sample]) -> Result<(), ToolFailure> {
    let mut current = &samples[0].value;
    let end = samples.last().expect("validated samples").at;
    let start = Instant::now();
    pause_until(start).await?;
    let result = unless_cancelled(async {
        send(session, current, TouchPhase::Began).await?;
        for sample in &samples[1..] {
            pause_until(start + sample.at).await?;
            // A repeated intermediate position records a hold on devices that buffer
            // the entire gesture before playing it. A tap needs just a down and an up.
            if current != &sample.value || sample.at < end {
                send(session, &sample.value, TouchPhase::Moved).await?;
                current = &sample.value;
            }
        }
        pause_until(Instant::now()).await?;
        send(session, current, TouchPhase::Ended).await
    })
    .await
    .and_then(|result| result.map_err(ToolFailure::from));
    if result.is_err() {
        // Lift at the last delivered positions, even if a backend accepted just part of a frame.
        let _ = send(session, current, TouchPhase::Cancelled).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DeviceDescriptor, DeviceError, DisplayInfo};
    use std::sync::Mutex;

    struct Session {
        caps: Capabilities,
        frames: Mutex<Vec<Vec<TouchPoint>>>,
    }

    #[async_trait::async_trait]
    impl DeviceSession for Session {
        fn device(&self) -> DeviceDescriptor {
            crate::testing::sample_devices("test").remove(0)
        }

        fn capabilities(&self) -> Capabilities {
            self.caps
        }

        fn display_info(&self) -> Option<DisplayInfo> {
            Some(DisplayInfo {
                pixel_width: 320.0,
                pixel_height: 640.0,
                scale: 1.0,
            })
        }

        async fn send_touches(&self, touches: &[TouchPoint]) -> DeviceResult<()> {
            self.frames.lock().unwrap().push(touches.to_vec());
            if touches[0].phase == TouchPhase::Moved {
                return Err(DeviceError::OperationFailed("Failed move.".into()));
            }
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn checks_capabilities_and_cancels_the_whole_pair_on_delivery_error() {
        let args = json!({"kind":"pan","dx":10});
        let call = Gesture::parse(&Args::new("gesture", args.as_object().unwrap())).unwrap();
        let mut session = Session {
            caps: Capabilities::TOUCH,
            frames: Mutex::default(),
        };
        assert!(
            call.run(&session, async || Ok(()))
                .await
                .unwrap_err()
                .to_string()
                .contains("multi-touch")
        );
        assert!(session.frames.lock().unwrap().is_empty());

        session.caps = Capabilities::TOUCH | Capabilities::MULTI_TOUCH;
        assert_eq!(
            call.run(&session, async || Ok(())).await.unwrap_err(),
            ToolFailure::Failed("Failed move.".into())
        );
        let frames = session.frames.lock().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, phase) in
            frames
                .iter()
                .zip([TouchPhase::Began, TouchPhase::Moved, TouchPhase::Cancelled])
        {
            assert_eq!(frame.len(), 2);
            for (finger, point) in frame.iter().enumerate() {
                assert_eq!((point.finger, point.phase), (finger as u8, phase));
            }
        }
    }
}
