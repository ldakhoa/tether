//! What a tool uses when its caller leaves an argument out. The command line's `--help` names
//! these numbers, and a test there holds its text to them.

use crate::model::LogLevel;

pub use super::settle::{
    DEFAULT_TIMEOUT_MS as SETTLE_TIMEOUT_MS, MAX_TIMEOUT_MS as SETTLE_MAX_TIMEOUT_MS,
};

pub const LONG_PRESS_MS: u64 = 800;
pub const SWIPE_MS: u64 = 300;
/// How long a drag rests on its first point before it moves.
pub const DRAG_HOLD_MS: u64 = 600;
/// The share of the screen or container one scroll drag covers.
pub const SCROLL_DISTANCE: f64 = 0.5;
pub const SCROLL_PASSES: i64 = 10;
/// How many rows `set_picker_value` turns a wheel at most.
pub const PICKER_STEPS: i64 = 12;
/// How long `wait_for` waits.
pub const WAIT_MS: u64 = 5_000;
/// The farthest each finger of a two-finger gesture starts from the centre, in points.
pub const PINCH_RADIUS: f64 = 40.0;
pub const FINGER: i64 = 1;
pub const REVIEW_LIMIT: i64 = 20;
pub const REPORT_LIMIT: i64 = 20;
pub const LOG_SECONDS: i64 = 300;
pub const LOG_LINES: i64 = 100;
pub const LOG_LEVEL: LogLevel = LogLevel::Notice;
