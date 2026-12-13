//! One person per device across a fleet: the grace period a hub sets for every Mac, and how
//! people write it.
//!
//! A Mac joined to a hub keeps each device for one holder at a time. When a person leaves a
//! device, it waits for them for the grace period before anyone else can use it without asking.
//! The hub sets one grace period for the fleet and sends it in its welcome; a Mac that is not
//! joined uses its own (`tether serve --session-grace`).

use std::time::Duration;

/// The grace period when nobody sets one: five minutes.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(300);

/// The shortest grace period accepted.
pub const MIN_GRACE: Duration = Duration::from_secs(10);

/// The longest grace period accepted.
pub const MAX_GRACE: Duration = Duration::from_secs(24 * 3600);

/// A grace period as people write it, `90s`, `5m`, `1h` or a number of seconds, between
/// [`MIN_GRACE`] and [`MAX_GRACE`]. Fails with a sentence naming `option`.
pub fn parse_grace(text: &str, option: &str) -> Result<Duration, String> {
    let (digits, unit) = match text.char_indices().last() {
        Some((index, 's')) => (&text[..index], 1),
        Some((index, 'm')) => (&text[..index], 60),
        Some((index, 'h')) => (&text[..index], 3600),
        _ => (text, 1),
    };
    let seconds = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
        .and_then(|number| number.checked_mul(unit))
        .map(Duration::from_secs);
    match seconds {
        Some(grace) if (MIN_GRACE..=MAX_GRACE).contains(&grace) => Ok(grace),
        _ => Err(format!(
            "{option} expects a duration from 10s to 24h, such as 90s or 5m"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grace_period_is_written_in_seconds_minutes_or_hours() {
        for (text, seconds) in [
            ("90s", 90),
            ("5m", 300),
            ("1h", 3600),
            ("45", 45),
            ("10s", 10),
        ] {
            assert_eq!(
                parse_grace(text, "--session-grace"),
                Ok(Duration::from_secs(seconds)),
                "{text}"
            );
        }
        for text in ["9s", "25h", "five", "5 m", "-5m", "m", "", "5d", "+5m"] {
            let error = parse_grace(text, "--session-grace").unwrap_err();
            assert!(
                error.starts_with("--session-grace expects"),
                "{text}: {error}"
            );
        }
    }
}
