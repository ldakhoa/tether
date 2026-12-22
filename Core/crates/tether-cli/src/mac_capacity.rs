//! The values of the settings that say how much runs on a Mac: how many devices, what each counts
//! and takes, and how long a start may take. The daemon reads the same text again
//! (`DaemonOptions`), so what counts here is that a wrong value stops at the terminal.

use std::time::Duration;

/// The default of a start timeout: the time each stage of a start has without one.
pub const AUTO: &str = "auto";
/// What a limit that is not set reads.
pub const OFF: &str = "off";
/// What devices count in `agent-devices` when nothing is set.
pub const WEIGHTS: &str = "ios=1,slim=1,android=2";
/// The careful estimate of what a running device takes when nothing is set.
pub const MEMORY: &str = "ios=1.5G,slim=1G,android=4G";

const KINDS: [&str; 3] = ["ios", "slim", "android"];
const GIB: u64 = 1 << 30;

/// `off`, or a whole number from 1 to `most`.
pub fn check_count(text: &str, label: &str, most: u32) -> Result<(), String> {
    if text.trim() == OFF {
        return Ok(());
    }
    check_number(text, label, most).map_err(|error| format!("{error}, or off"))
}

/// A whole number from 1 to `most`.
pub fn check_number(text: &str, label: &str, most: u32) -> Result<(), String> {
    let text = text.trim();
    let number = text.bytes().all(|byte| byte.is_ascii_digit());
    match text.parse::<u32>() {
        Ok(count) if number && (1..=most).contains(&count) => Ok(()),
        _ => Err(format!("{label} expects a number from 1 to {most}")),
    }
}

/// `text` in thousandths: digits, and at most three more after a dot.
fn thousandths(text: &str) -> Option<u64> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(whole) || !digits(part) || part.len() > 3 {
        return None;
    }
    let part: u64 = format!("{part:0<3}").parse().ok()?;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(part)
}

/// Bytes, from gigabytes such as `16G` or `1.5G`.
fn bytes(text: &str) -> Option<u64> {
    let gigabytes = thousandths(text.strip_suffix('G')?)?;
    (gigabytes <= 1_048_576_000).then(|| (gigabytes * (GIB / 8)) / 125)
}

/// `kind=value` entries separated by commas, each kind at most once. A kind that is left out keeps
/// its default.
fn check_each(text: &str, right: impl Fn(&str) -> bool) -> bool {
    let mut seen = Vec::new();
    text.split(',').all(|entry| {
        let Some((kind, value)) = entry.trim().split_once('=') else {
            return false;
        };
        let new = KINDS.contains(&kind) && !seen.contains(&kind);
        seen.push(kind);
        new && right(value)
    })
}

pub fn check_weights(text: &str, label: &str) -> Result<(), String> {
    let right = |value: &str| {
        thousandths(value).is_some_and(|n| (250..=16_000).contains(&n) && n % 250 == 0)
    };
    if check_each(text, right) {
        return Ok(());
    }
    Err(format!(
        "{label} expects what each kind counts, such as {WEIGHTS}, from 0.25 to 16 in steps of 0.25"
    ))
}

pub fn check_memory(text: &str, label: &str) -> Result<(), String> {
    let right = |value: &str| bytes(value).is_some_and(|size| size >= GIB / 4);
    if check_each(text, right) {
        return Ok(());
    }
    Err(format!(
        "{label} expects the memory each kind takes, such as {MEMORY}, from 0.25G"
    ))
}

/// `off`, or gigabytes up to `memory`, all this Mac has. Zero lets the devices take all of it.
pub fn check_reserve(text: &str, label: &str, memory: Option<u64>) -> Result<(), String> {
    let text = text.trim();
    if text == OFF {
        return Ok(());
    }
    let size = if text == "0" { Some(0) } else { bytes(text) };
    match (size, memory) {
        (Some(size), Some(memory)) if size > memory => Err(format!(
            "{label} is more memory than this Mac has ({}G)",
            memory / GIB
        )),
        (Some(_), _) => Ok(()),
        (None, _) => Err(format!(
            "{label} expects memory such as 8G or 1.5G, 0, or off"
        )),
    }
}

/// `auto`, or a time from 30 seconds to 15 minutes.
pub fn check_start_timeout(text: &str, label: &str) -> Result<(), String> {
    if text.trim() == AUTO {
        return Ok(());
    }
    check_timeout(text, label).map_err(|error| format!("{error}, or auto"))
}

pub fn check_timeout(text: &str, label: &str) -> Result<(), String> {
    let range = Duration::from_secs(30)..=Duration::from_secs(15 * 60);
    match tether_hub_link::sessions::parse_grace(text.trim(), label) {
        Ok(time) if range.contains(&time) => Ok(()),
        _ => Err(format!("{label} expects a time from 30s to 15m")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_weights_are_read_exactly() {
        assert_eq!(bytes("1.5G"), Some(3 << 29));
        assert_eq!(bytes("0.25G"), Some(1 << 28));
        assert_eq!(bytes("16G"), Some(16 << 30));
        for wrong in [
            "", "G", "1", "1.G", ".5G", "1.2345G", "-1G", "1g", "9999999G",
        ] {
            assert_eq!(bytes(wrong), None, "{wrong}");
        }
        assert_eq!(thousandths("1.25"), Some(1250));
        assert_eq!(thousandths("99999999999999999999"), None);
        check_weights(WEIGHTS, "x").unwrap();
        check_memory(MEMORY, "x").unwrap();
        check_weights("android=16, slim=0.25", "x").unwrap();
    }

    #[test]
    fn the_memory_to_keep_is_at_most_all_of_it() {
        let memory = Some(16 * GIB);
        for right in ["off", "0", "0.5G", "16G"] {
            check_reserve(right, "x", memory).unwrap();
        }
        let error = check_reserve("16.5G", "reserve-memory", memory).unwrap_err();
        assert!(error.contains("16G"), "{error}");
        check_reserve("16.5G", "x", None).unwrap();
        assert!(check_reserve("8", "x", memory).is_err());
    }
}
