//! What a Mac that keeps one person per device lets start: the fleet's load limit and the cap on
//! devices agents keep, as the hub's and `tether serve`'s options write them, and when a load
//! report is over the limit.
//!
//! The Mac decides (it refuses to hand out a free device while it is over the limit); the hub
//! only shows which Macs are over it, from the same reports, so the two agree.

use crate::protocol::{DEFAULT_LOAD_LIMIT_PERCENT, LoadReport, MAX_AGENT_DEVICES};

/// The lowest load limit an option takes, in percent.
pub const MIN_LOAD_LIMIT_PERCENT: u32 = 1;
/// The highest load limit an option takes, in percent; `off` is the way to have none.
pub const MAX_LOAD_LIMIT_PERCENT: u32 = 99;

/// Reads a load limit: a percentage of processor or memory use from 1 to 99 (`80`, `80%`), or
/// `off` for none. `None` is no limit.
pub fn parse_load_limit(text: &str, option: &str) -> Result<Option<u32>, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let digits = text.strip_suffix('%').unwrap_or(text);
    match digits.parse::<u32>() {
        Ok(percent)
            if digits.bytes().all(|b| b.is_ascii_digit())
                && (MIN_LOAD_LIMIT_PERCENT..=MAX_LOAD_LIMIT_PERCENT).contains(&percent) =>
        {
            Ok(Some(percent))
        }
        _ => Err(format!(
            "{option} expects a percentage from 1 to 99, such as {DEFAULT_LOAD_LIMIT_PERCENT}, or off"
        )),
    }
}

/// Reads the cap on devices agents keep on one Mac: a number from 1 to [`MAX_AGENT_DEVICES`],
/// or `auto` for half the Mac's memory in gigabytes (at least 1, at most 8). `None` is `auto`.
pub fn parse_agent_devices(text: &str, option: &str) -> Result<Option<u32>, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("auto") {
        return Ok(None);
    }
    match text.parse::<u32>() {
        Ok(count)
            if text.bytes().all(|b| b.is_ascii_digit())
                && (1..=MAX_AGENT_DEVICES).contains(&count) =>
        {
            Ok(Some(count))
        }
        _ => Err(format!(
            "{option} expects a number of devices from 1 to {MAX_AGENT_DEVICES}, or auto"
        )),
    }
}

/// Which readings of a load report are over a limit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Overload {
    pub cpu: bool,
    pub memory: bool,
}

impl Overload {
    /// Whether either reading is over.
    pub fn any(self) -> bool {
        self.cpu || self.memory
    }
}

/// Which of `report`'s readings are over `limit` percent. Processor use does not count while a
/// device on the Mac is starting: a simulator's boot fills the processor for a minute, and the
/// limit is there to keep a Mac from taking more than it can run, not to refuse everyone while one
/// device boots.
pub fn overload(report: &LoadReport, limit: u32) -> Overload {
    let limit = f64::from(limit);
    Overload {
        cpu: !report.starting_device && report.cpu_percent > limit,
        memory: report.memory_percent > limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(cpu: f64, memory: f64, starting_device: bool) -> LoadReport {
        LoadReport {
            cpu_percent: cpu,
            memory_percent: memory,
            memory_total_bytes: 16 << 30,
            starting_device,
        }
    }

    #[test]
    fn a_load_limit_is_a_percentage_or_off() {
        assert_eq!(parse_load_limit("80", "--load-limit"), Ok(Some(80)));
        assert_eq!(parse_load_limit("5%", "--load-limit"), Ok(Some(5)));
        assert_eq!(parse_load_limit(" 99 ", "--load-limit"), Ok(Some(99)));
        assert_eq!(parse_load_limit("off", "--load-limit"), Ok(None));
        assert_eq!(parse_load_limit("OFF", "--load-limit"), Ok(None));
        for text in ["0", "100", "-5", "+5", "eighty", "", "80 %", "1.5"] {
            let error = parse_load_limit(text, "--load-limit").unwrap_err();
            assert!(error.contains("--load-limit"), "{text}: {error}");
        }
    }

    #[test]
    fn an_agents_cap_is_a_count_or_auto() {
        assert_eq!(parse_agent_devices("1", "--agent-devices"), Ok(Some(1)));
        assert_eq!(parse_agent_devices("64", "--agent-devices"), Ok(Some(64)));
        assert_eq!(parse_agent_devices("auto", "--agent-devices"), Ok(None));
        for text in ["0", "65", "-1", "+2", "two", ""] {
            assert!(
                parse_agent_devices(text, "--agent-devices").is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn the_processor_does_not_count_while_a_device_starts() {
        assert_eq!(
            overload(&report(50.0, 50.0, false), 80),
            Overload::default()
        );
        assert_eq!(
            overload(&report(90.0, 50.0, false), 80),
            Overload {
                cpu: true,
                memory: false
            }
        );
        assert_eq!(overload(&report(90.0, 50.0, true), 80), Overload::default());
        assert_eq!(
            overload(&report(90.0, 85.0, true), 80),
            Overload {
                cpu: false,
                memory: true
            }
        );
        // At the limit is not over it.
        assert!(!overload(&report(80.0, 80.0, false), 80).any());
    }
}
