//! The values of the settings that say how much runs on a Mac: how many devices, what each counts
//! and takes, and how long a start may take. The daemon reads the same text again
//! (`DaemonOptions`), so what counts here is that a wrong value stops at the terminal.

use std::net::IpAddr;
use std::path::Path;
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

/// A time as people write it: `90s`, `5m`, `1h`, `30d` or a number of seconds.
fn span(text: &str) -> Option<Duration> {
    let text = text.trim();
    let (digits, unit) = match text.char_indices().last()? {
        (index, 's') => (&text[..index], 1),
        (index, 'm') => (&text[..index], 60),
        (index, 'h') => (&text[..index], 3600),
        (index, 'd') => (&text[..index], 24 * 3600),
        _ => (text, 1),
    };
    let whole = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    let seconds = whole.then(|| digits.parse::<u64>().ok()).flatten()?;
    seconds.checked_mul(unit).map(Duration::from_secs)
}

/// `off`, or a time from `least` to `most`.
fn check_span(text: &str, label: &str, least: &str, most: &str) -> Result<(), String> {
    let right = |time| Some(time) >= span(least) && Some(time) <= span(most);
    if text.trim() == OFF || span(text).is_some_and(right) {
        return Ok(());
    }
    Err(format!(
        "{label} expects a time from {least} to {most}, or off"
    ))
}

pub fn check_command_timeout(text: &str, label: &str) -> Result<(), String> {
    check_span(text, label, "10s", "30m")
}

pub fn check_idle_shutdown(text: &str, label: &str) -> Result<(), String> {
    check_span(text, label, "1m", "24h")
}

pub fn check_idle_delete(text: &str, label: &str) -> Result<(), String> {
    check_span(text, label, "10m", "30d")
}

/// Gigabytes of disk space, from 1 to 500.
pub fn check_free_disk(text: &str, label: &str) -> Result<(), String> {
    if bytes(text.trim()).is_some_and(|size| (GIB..=500 * GIB).contains(&size)) {
        return Ok(());
    }
    Err(format!(
        "{label} expects disk space from 1G to 500G, such as 20G"
    ))
}

/// `auto`, or frames per second from 1 to 60.
pub fn check_fps(text: &str, label: &str) -> Result<(), String> {
    if text.trim() == AUTO {
        return Ok(());
    }
    check_number(text, label, 60).map_err(|error| format!("{error}, or auto"))
}

/// `auto`, `off` (or 0) for no limit, or the pixels of a picture's longer side.
pub fn check_max_size(text: &str, label: &str) -> Result<(), String> {
    let text = text.trim();
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    match text.parse::<u32>() {
        _ if text == AUTO || text == OFF => Ok(()),
        Ok(size) if digits && (size == 0 || (160..=16_384).contains(&size)) => Ok(()),
        _ => Err(format!(
            "{label} expects pixels from 160 to 16384, off or auto"
        )),
    }
}

/// `auto`, or the absolute path of a program. Whether it runs here is for the daemon to say: the file
/// may come later, or go.
pub fn check_adb(text: &str, label: &str) -> Result<(), String> {
    let text = text.trim();
    let absolute = Path::new(text).is_absolute() && !text.ends_with('/');
    if text == AUTO || (absolute && text.len() <= 1024 && !text.chars().any(char::is_control)) {
        return Ok(());
    }
    Err(format!("{label} expects the absolute path of adb, or auto"))
}

/// `auto`, or up to four addresses, each once.
pub fn check_dns(text: &str, label: &str) -> Result<(), String> {
    if text.trim() == AUTO {
        return Ok(());
    }
    let mut seen: Vec<IpAddr> = Vec::new();
    let right = text.split(',').all(|entry| {
        let Ok(address) = entry.trim().parse::<IpAddr>() else {
            return false;
        };
        let new = !seen.contains(&address);
        seen.push(address);
        new && !address.is_unspecified() && !address.is_multicast()
    });
    if right && seen.len() <= 4 {
        return Ok(());
    }
    Err(format!(
        "{label} expects up to 4 addresses of DNS servers separated by commas, each once, or auto"
    ))
}

/// `auto`, or a port a program without special rights may open.
pub fn check_port(text: &str, label: &str) -> Result<(), String> {
    let text = text.trim();
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    match text.parse::<u16>() {
        _ if text == AUTO => Ok(()),
        Ok(port) if digits && port >= 1024 => Ok(()),
        _ => Err(format!(
            "{label} expects a port from 1024 to 65535, or auto"
        )),
    }
}

/// The memory pressure at which something waits, in the words macOS uses for it.
pub fn check_pressure(text: &str, label: &str) -> Result<(), String> {
    if matches!(text.trim(), OFF | "warn" | "critical") {
        return Ok(());
    }
    Err(format!("{label} expects off, warn or critical"))
}

/// `off`, or a share of the memory from 1 to 90 percent.
pub fn check_warm_free_memory(text: &str, label: &str) -> Result<(), String> {
    match text.trim().strip_suffix('%') {
        // The daemon takes no space before the sign either.
        Some(digits) if !digits.ends_with(char::is_whitespace) => check_number(digits, label, 90),
        _ => check_count(text, label, 90),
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
    fn the_disk_space_kept_free_has_two_ends() {
        for right in ["1G", "4G", "1.5G", "500G", " 20G "] {
            check_free_disk(right, "x").unwrap();
        }
        for wrong in ["", "0", "4", "0.9G", "500.1G", "off", "20g", "20GB"] {
            assert!(check_free_disk(wrong, "x").is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_picture_has_a_rate_and_a_size() {
        for right in ["auto", "1", "60", " 24 "] {
            check_fps(right, "x").unwrap();
        }
        for wrong in ["", "0", "61", "+5", "off"] {
            assert!(check_fps(wrong, "x").is_err(), "{wrong}");
        }
        for right in ["auto", "off", "0", "160", "16384", " 1280 "] {
            check_max_size(right, "x").unwrap();
        }
        for wrong in ["", "1", "159", "16385", "+800", "720p"] {
            assert!(check_max_size(wrong, "x").is_err(), "{wrong}");
        }
    }

    #[test]
    fn android_tools_are_named_exactly() {
        for right in [
            "auto",
            "/opt/homebrew/bin/adb",
            " /Users/someone/My SDK/adb ",
        ] {
            check_adb(right, "x").unwrap();
        }
        for wrong in ["", "adb", "bin/adb", "/", "/opt/bin/", "/opt/a\ndb"] {
            assert!(check_adb(wrong, "x").is_err(), "{wrong}");
        }
        for right in ["auto", "192.0.2.1", "192.0.2.1, 2001:db8::1"] {
            check_dns(right, "x").unwrap();
        }
        for wrong in [
            "",
            ",",
            "192.0.2",
            "224.0.0.1",
            "::",
            "192.0.2.1 192.0.2.2",
            "192.0.2.1:53",
        ] {
            assert!(check_dns(wrong, "x").is_err(), "{wrong}");
        }
        for right in ["auto", "1024", "65535"] {
            check_port(right, "x").unwrap();
        }
        for wrong in ["", "0", "1023", "65536", "-9000"] {
            assert!(check_port(wrong, "x").is_err(), "{wrong}");
        }
    }

    #[test]
    fn memory_is_a_level_or_a_share() {
        for right in ["off", "warn", " critical "] {
            check_pressure(right, "x").unwrap();
        }
        for wrong in ["", "Warn", "normal", "2"] {
            assert!(check_pressure(wrong, "x").is_err(), "{wrong}");
        }
        for right in ["off", "1", "90", "25%"] {
            check_warm_free_memory(right, "x").unwrap();
        }
        for wrong in ["", "%", "0", "91", "25 %", "off%"] {
            assert!(check_warm_free_memory(wrong, "x").is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_time_may_be_given_in_days() {
        assert_eq!(span("30d"), Some(Duration::from_secs(30 * 24 * 3600)));
        assert_eq!(span("90"), Some(Duration::from_secs(90)));
        for wrong in [
            "",
            "d",
            "1.5h",
            "-1m",
            "1w",
            "1h30m",
            "99999999999999999999d",
        ] {
            assert_eq!(span(wrong), None, "{wrong}");
        }
        for right in ["off", "1m", "60", "24h", "1d"] {
            check_idle_shutdown(right, "x").unwrap();
        }
        let error = check_idle_delete("31d", "idle-delete").unwrap_err();
        assert_eq!(error, "idle-delete expects a time from 10m to 30d, or off");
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
