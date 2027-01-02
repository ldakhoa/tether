use std::collections::{HashMap, HashSet};

use crate::lease_channel::hosts::AllowHosts;

/// One option a command takes: a flag, or a value with a placeholder name for `--help`.
#[derive(Clone, Copy, Debug)]
pub struct Opt {
    pub long: &'static str,
    pub short: Option<char>,
    pub value: Option<&'static str>,
    pub help: &'static str,
}

impl Opt {
    pub const fn flag(long: &'static str, help: &'static str) -> Self {
        Self {
            long,
            short: None,
            value: None,
            help,
        }
    }

    pub const fn value(long: &'static str, value: &'static str, help: &'static str) -> Self {
        Self {
            long,
            short: None,
            value: Some(value),
            help,
        }
    }

    pub const fn short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FleetDeviceAccess {
    /// The folder `device_files` may read and write, from `--allow-files`.
    pub files: Option<std::path::PathBuf>,
    /// Offer `device_ports`, from `--allow-ports`.
    pub ports: bool,
    /// The hosts beyond this machine a `reverse` rule may lead to, from `--allow-hosts`.
    pub hosts: Option<AllowHosts>,
    /// Let `device_ports` lead an emulator's web traffic through this machine, from
    /// `--allow-egress`.
    pub egress: bool,
    /// Offer `device_app` and `device_state`, from `--allow-device-changes`.
    pub device_changes: bool,
    /// Offer `device_logs`, from `--allow-logs`.
    pub logs: bool,
    /// Offer `run_in_guest`, from `--allow-guest-commands`.
    pub guest_commands: bool,
    /// Offer `save_baseline`, from `--allow-save-baseline`.
    pub save_baseline: bool,
    /// Offer `device_adb`, from `--allow-adb`.
    pub adb: bool,
    pub recordings: bool,
    pub flow_files: bool,
    pub save_flows: bool,
    pub clear_state: bool,
    pub installs: bool,
    /// Let a download by URL go to this machine and private networks, from
    /// `--allow-private-downloads`.
    pub private_downloads: bool,
    /// Any screen sharing, including an owner-only watch.
    pub share_live: bool,
    pub watch_private: bool,
    pub live_grid: bool,
    pub share_verified_flows: bool,
    /// `--physical`: offer and claim only the enrolled lab phones the token's device pool names,
    /// never simulators or emulators (docs/fleet-lab-phones.md).
    pub physical: bool,
}

impl FleetDeviceAccess {
    pub(crate) fn watch_private(parsed: &Parsed) -> Result<bool, String> {
        if !parsed.has("watch-private") {
            return Ok(false);
        }
        for option in [
            "share-live",
            "live-grid",
            "share-verified-flows",
            "physical",
        ] {
            if parsed.has(option) {
                return Err(format!("--watch-private cannot be used with --{option}"));
            }
        }
        Ok(true)
    }

    /// The folder `--allow-files` names, resolved.
    pub fn folder(parsed: &Parsed) -> Result<Option<std::path::PathBuf>, String> {
        let Some(folder) = parsed.value("allow-files") else {
            return Ok(None);
        };
        std::path::Path::new(folder)
            .canonicalize()
            .ok()
            .filter(|folder| folder.is_dir())
            .map(Some)
            .ok_or_else(|| "--allow-files needs an existing folder".into())
    }

    /// The hosts `--allow-hosts` names, which only port rules use. Given twice, it names both.
    pub fn hosts(parsed: &Parsed) -> Result<Option<AllowHosts>, String> {
        let given = parsed.values("allow-hosts");
        if given.is_empty() {
            return Ok(None);
        }
        if !parsed.has("allow-ports") {
            return Err("--allow-hosts requires --allow-ports".into());
        }
        given.join(",").parse().map(Some)
    }

    /// Whether `--allow-egress` is given, which is one more use of the ports.
    pub fn egress(parsed: &Parsed) -> Result<bool, String> {
        let given = parsed.has("allow-egress");
        if given && !parsed.has("allow-ports") {
            return Err("--allow-egress requires --allow-ports".into());
        }
        Ok(given)
    }

    pub fn parse(parsed: &Parsed) -> Result<Option<Self>, String> {
        if !parsed.has("allow-devices") {
            for flag in [
                "allow-recordings",
                "allow-flow-files",
                "allow-save-flows",
                "allow-installs",
                "allow-private-downloads",
                "allow-clear-state",
                "share-live",
                "watch-private",
                "live-grid",
                "share-verified-flows",
                "allow-files",
                "allow-ports",
                "allow-hosts",
                "allow-egress",
                "allow-device-changes",
                "allow-logs",
                "allow-guest-commands",
                "allow-save-baseline",
                "allow-adb",
                "physical",
            ] {
                if parsed.has(flag) || parsed.value(flag).is_some() {
                    return Err(format!("--{flag} requires --allow-devices"));
                }
            }
            return Ok(None);
        }
        if parsed.has("live-grid") && !parsed.has("share-live") {
            return Err("--live-grid requires --share-live".into());
        }
        if parsed.has("share-verified-flows")
            && !(parsed.has("share-live") && parsed.has("allow-clear-state"))
        {
            return Err(
                "--share-verified-flows requires --share-live and --allow-clear-state".into(),
            );
        }
        Ok(Some(Self {
            files: Self::folder(parsed)?,
            ports: parsed.has("allow-ports"),
            hosts: Self::hosts(parsed)?,
            egress: Self::egress(parsed)?,
            device_changes: parsed.has("allow-device-changes"),
            logs: parsed.has("allow-logs"),
            guest_commands: parsed.has("allow-guest-commands"),
            save_baseline: parsed.has("allow-save-baseline"),
            adb: parsed.has("allow-adb"),
            recordings: parsed.has("allow-recordings"),
            flow_files: parsed.has("allow-flow-files"),
            save_flows: parsed.has("allow-save-flows"),
            clear_state: parsed.has("allow-clear-state"),
            installs: parsed.has("allow-installs"),
            private_downloads: parsed.has("allow-private-downloads"),
            share_live: parsed.has("share-live") || parsed.has("watch-private"),
            watch_private: Self::watch_private(parsed)?,
            live_grid: parsed.has("live-grid"),
            share_verified_flows: parsed.has("share-verified-flows"),
            physical: parsed.has("physical"),
        }))
    }
}

#[derive(Default, Debug)]
pub struct Parsed {
    pub positionals: Vec<String>,
    pub connection_url: Option<String>,
    /// Everything after a bare `--`.
    pub rest: Vec<String>,
    values: HashMap<&'static str, Vec<String>>,
    flags: HashSet<&'static str>,
}

impl Parsed {
    pub fn set_default_hub(&mut self, origin: String) {
        self.values.entry("hub").or_insert_with(|| vec![origin]);
    }

    /// The options in `keep`, with other positionals: what one command hands to the code of
    /// another one.
    pub(crate) fn handed_on(&self, positionals: Vec<String>, keep: &[&str]) -> Self {
        Self {
            positionals,
            values: self
                .values
                .iter()
                .filter(|(name, _)| keep.contains(name))
                .map(|(name, values)| (*name, values.clone()))
                .collect(),
            flags: self
                .flags
                .iter()
                .filter(|name| keep.contains(name))
                .copied()
                .collect(),
            ..Self::default()
        }
    }

    pub(crate) fn set_value(&mut self, name: &'static str, value: String) {
        self.values.insert(name, vec![value]);
    }

    /// The last value given for `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values(name).last().map(String::as_str)
    }

    /// Without the first `count` words, for a command under another one.
    pub fn after(mut self, count: usize) -> Self {
        self.positionals.drain(..count.min(self.positionals.len()));
        self
    }

    pub fn values(&self, name: &str) -> &[String] {
        self.values.get(name).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn has(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
}

/// A number, or numbers joined by commas such as a coordinate.
fn looks_like_number(text: &str) -> bool {
    text.split(',').all(|part| part.parse::<f64>().is_ok())
}

/// Reads `args` against `options`. Negative numbers are arguments, not options.
pub fn parse(args: &[String], options: &[&Opt]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut index = 0;
    while index < args.len() {
        let token = &args[index];
        index += 1;
        if token == "--" {
            parsed.rest = args[index..].to_vec();
            break;
        }
        let option = if let Some(long) = token.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (long, None),
            };
            let option = options
                .iter()
                .find(|o| o.long == name)
                .ok_or_else(|| format!("unknown option --{name}"))?;
            Some((**option, attached))
        } else if token.len() > 1 && token.starts_with('-') && !looks_like_number(token) {
            let mut chars = token[1..].chars();
            let short = chars.next().unwrap_or('-');
            let option = options
                .iter()
                .find(|o| o.short == Some(short))
                .ok_or_else(|| format!("unknown option -{short}"))?;
            let attached = chars.as_str();
            Some((
                **option,
                (!attached.is_empty()).then(|| attached.to_owned()),
            ))
        } else {
            None
        };
        let Some((option, attached)) = option else {
            parsed.positionals.push(token.clone());
            continue;
        };
        match option.value {
            None => {
                if attached.is_some() {
                    return Err(format!("--{} takes no value", option.long));
                }
                parsed.flags.insert(option.long);
            }
            Some(placeholder) => {
                let value = match attached {
                    Some(value) => value,
                    None => {
                        let next = args.get(index).ok_or_else(|| {
                            format!("--{} needs a value: <{placeholder}>", option.long)
                        })?;
                        index += 1;
                        next.clone()
                    }
                };
                parsed.values.entry(option.long).or_default().push(value);
            }
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTIONS: [Opt; 3] = [
        Opt::value("out", "file", "").short('o'),
        Opt::flag("all", ""),
        Opt::value("x", "x", ""),
    ];

    fn read(args: &[&str]) -> Result<Parsed, String> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        parse(&args, &OPTIONS.iter().collect::<Vec<_>>())
    }

    #[test]
    fn reads_values_flags_and_positionals() {
        let parsed = read(&["one", "--out", "a.png", "--all", "-ob.png", "two"]).unwrap();
        assert_eq!(parsed.positionals, ["one", "two"]);
        assert_eq!(parsed.value("out"), Some("b.png"));
        assert_eq!(parsed.values("out"), ["a.png", "b.png"]);
        assert!(parsed.has("all"));
    }

    #[test]
    fn equals_form_negative_numbers_and_the_rest() {
        let parsed = read(&["--x=-5", "-3.5", "--", "--all", "-o"]).unwrap();
        assert_eq!(parsed.value("x"), Some("-5"));
        assert_eq!(parsed.positionals, ["-3.5"]);
        assert_eq!(parsed.rest, ["--all", "-o"]);
        assert!(!parsed.has("all"));
    }

    #[test]
    fn a_value_option_takes_the_next_word_even_when_it_looks_like_an_option() {
        let parsed = read(&["--x", "-5"]).unwrap();
        assert_eq!(parsed.value("x"), Some("-5"));
    }

    #[test]
    fn rejects_what_it_does_not_know() {
        assert_eq!(read(&["--nope"]).unwrap_err(), "unknown option --nope");
        assert_eq!(read(&["-q"]).unwrap_err(), "unknown option -q");
        assert_eq!(read(&["--out"]).unwrap_err(), "--out needs a value: <file>");
        assert_eq!(read(&["--all=1"]).unwrap_err(), "--all takes no value");
    }
}
