//! The duration that `--since` options and `since` queries take: how far to look back. One
//! reading for every command, so that `3d` means the same everywhere.

/// The furthest back a duration may reach.
const MAX_SECONDS: i64 = 400 * 86_400;

/// What to say to a `--since` that is not such a duration.
pub const INVALID: &str = "--since needs a duration such as 90m, 24h or 7d, up to 400d.";

/// Reads a duration such as `90m`, `24h` or `7d` as seconds: minutes, hours or days, more than
/// none and at most 400 days. Anything else, also a unit it does not know, is `None`.
pub fn seconds(text: &str) -> Option<i64> {
    let text = text.trim();
    let (number, unit) = [("m", 60), ("h", 3600), ("d", 86_400)]
        .into_iter()
        .find_map(|(name, seconds)| Some((text.strip_suffix(name)?, seconds)))?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<i64>()
        .ok()
        .filter(|count| *count > 0)
        .and_then(|count| count.checked_mul(unit))
        .filter(|seconds| *seconds <= MAX_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_is_minutes_hours_or_days_and_an_unknown_unit_is_refused() {
        assert_eq!(seconds("10m"), Some(600));
        assert_eq!(seconds("2h"), Some(7200));
        assert_eq!(seconds(" 3d "), Some(259_200));
        assert_eq!(seconds("400d"), Some(MAX_SECONDS));
        for text in [
            "",
            "m",
            "7",
            "1w",
            "90s",
            "5ms",
            "0d",
            "401d",
            "-1d",
            "+1d",
            "1.5h",
            "1 d",
            "9999999999999999999d",
        ] {
            assert_eq!(seconds(text), None, "{text:?}");
        }
    }
}
