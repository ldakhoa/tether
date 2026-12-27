//! What `tether-fleet worker serve` was started with. The first group are the arguments
//! `tether-fleet worker run` gives every worker, with the names `tether serve` has for them.
use std::path::PathBuf;
use std::time::Duration;

use tether_fleet_client::spec::{self, Opt};
use tether_hub_link::admission::parse_load_limit;
use tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT;
use tether_hub_link::sessions::parse_grace;

use super::approvals::Allowed;
use crate::workers::config::{MOST_FREE_MEMORY, PressureLimit};
use crate::workers::plan::Readings;

pub const OPTIONS: &[Opt] = &[
    Opt::value(
        "hub",
        "origin",
        "The hub to join. Its host token comes from TETHER_HUB_TOKEN.",
    ),
    Opt::value(
        "state-dir",
        "path",
        "This worker's own private folder. Absolute.",
    ),
    Opt::value(
        "fleet-worker-pool",
        "path",
        "The pool whose numbered slots limit how many workers run. Absolute.",
    ),
    Opt::value(
        "fleet-baseline",
        "name@version",
        "The Android baseline of the pool to make the device from.",
    ),
    Opt::value(
        "x86sim",
        "path",
        "Experimental. Absolute path to x86sim for a new single-use iPhone instead of an Android baseline. Requires --idle and --x86sim-model.",
    ),
    Opt::value(
        "x86sim-model",
        "model",
        "Installed iPhone model, such as iPhone 17 Pro.",
    ),
    Opt::value(
        "x86sim-os",
        "version",
        "Optional installed iOS version for --x86sim.",
    ),
    Opt::flag(
        "fleet-worker-warm",
        "Start the device before joining the hub. Needs --idle.",
    ),
    Opt::value(
        "fleet-worker-idle",
        "duration",
        "The same as --idle, as the supervisor writes it.",
    ),
    Opt::value(
        "idle",
        "duration",
        "Give up a device nobody took in this time, such as 30m.",
    ),
    Opt::value(
        "warm-pressure",
        "off|warn|critical",
        "With --fleet-worker-warm: the memory pressure at which no device is started ahead and one \
         that nobody took yet is given back (default critical).",
    ),
    Opt::value(
        "warm-free-memory",
        "percent",
        "With --fleet-worker-warm: start a device ahead only while this share of the memory is \
         free, 1 to 90, or off (default off).",
    ),
    Opt::value(
        "allow",
        "tools",
        "What agents may do without being asked, such as install_app,launch_app, or all. \
         Nobody can answer here: everything else that needs approval is refused.",
    ),
    Opt::flag(
        "fleet-agent-adb",
        "Let the agent that holds the device use adb on it: a shell, the apps and the files of \
         the whole device, without being asked. On Linux the device then has no network, as a \
         shell could otherwise reach what listens on this machine's loopback interface.",
    ),
    Opt::value(
        "load-limit",
        "percent",
        "Give nobody the device above this processor or memory use, or off (default 80). The \
         hub's own limit replaces it.",
    ),
    Opt::value(
        "memory-limit",
        "percent",
        "The same for memory alone, whatever the hub says (default off).",
    ),
    Opt::value(
        "max-lease",
        "duration",
        "End a lease after this time even when its agent is busy, such as 2h.",
    ),
    Opt::flag(
        "fleet-agent-screen",
        "Let the program that holds the device show its live screen and touch it (default off).",
    ),
    Opt::flag("json", "Write events as JSON lines."),
    Opt::flag("help", "Show this help.").short('h'),
];

/// Taken from a supervisor and without effect: this program opens no socket and no port, and
/// serves agents only.
const ACCEPTED: &[Opt] = &[
    Opt::value("socket", "path", ""),
    Opt::value("port", "port", ""),
    Opt::flag("detached", ""),
    Opt::flag("fleet-agent-access", ""),
    Opt::flag("fleet-agents-only", ""),
];

/// The worker either locks the selected Android baseline or uses the external launcher.
#[derive(Debug, Clone, PartialEq)]
pub enum Source<B = String> {
    Android(B),
    X86Sim(super::x86sim::Config),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub hub: String,
    pub state: PathBuf,
    pub pool: PathBuf,
    pub source: Source,
    pub warm: bool,
    pub idle: Option<Duration>,
    pub warm_pressure: PressureLimit,
    pub warm_free_memory: Option<u8>,
    pub allowed: Allowed,
    /// Whether the agent that holds the device may use adb on it.
    pub adb: bool,
    pub load_limit: Option<u32>,
    pub memory_limit: Option<u32>,
    pub max_lease: Option<Duration>,
    /// The live screen for whoever holds the device.
    pub screen: bool,
    pub json: bool,
}

pub fn help() -> String {
    let mut text = String::from(
        "Usage: tether-fleet worker serve --hub <origin> --state-dir <path> \
         --fleet-worker-pool <path>\n       (--fleet-baseline <name@version> | --x86sim <path> --x86sim-model <model> --idle <duration>) [options]\n\n\
         Makes one disposable device, joins the hub, gives the device to one agent, \
         deletes it and ends.\nOnly worker serve accepts --x86sim.\n",
    );
    for option in OPTIONS {
        let value = option.value.map(|v| format!(" <{v}>")).unwrap_or_default();
        text.push_str(&format!(
            "\n  --{}{value}\n      {}",
            option.long, option.help
        ));
    }
    text.push_str("\n\nSee docs/fleet-disposable-workers.md.");
    text
}

impl Options {
    /// Reads the arguments after `worker serve`; `None` when they ask for the help.
    pub fn parse(args: &[String]) -> Result<Option<Self>, String> {
        let known = OPTIONS.iter().chain(ACCEPTED).collect::<Vec<_>>();
        let parsed = spec::parse(args, &known)?;
        if parsed.has("help") {
            return Ok(None);
        }
        if let Some(word) = parsed.positionals.first().or(parsed.rest.first()) {
            return Err(format!("worker serve takes no argument like {word}."));
        }
        let needed = |name: &str| {
            parsed
                .value(name)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("worker serve needs --{name}."))
        };
        let folder = |name: &str| {
            let path = PathBuf::from(needed(name)?);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(format!("--{name} takes an absolute path."))
            }
        };
        let duration = |name: &str| {
            parsed
                .value(name)
                .map(|text| parse_grace(text, &format!("--{name}")))
                .transpose()
        };
        let limit = |name: &str, unset: Option<u32>| {
            parsed.value(name).map_or(Ok(unset), |text| {
                parse_load_limit(text, &format!("--{name}"))
            })
        };
        let idle = match (duration("idle")?, duration("fleet-worker-idle")?) {
            (Some(_), Some(_)) => {
                return Err("Give --idle or --fleet-worker-idle, not both.".into());
            }
            (one, other) => one.or(other),
        };
        let source = if parsed.value("x86sim").is_some() {
            for name in ["fleet-baseline", "fleet-agent-adb", "fleet-agent-screen"] {
                if parsed.has(name) || parsed.value(name).is_some() {
                    return Err(format!("--x86sim cannot be used with --{name}."));
                }
            }
            if idle.is_none() {
                return Err("--x86sim requires --idle (or --fleet-worker-idle).".into());
            }
            Source::X86Sim(super::x86sim::Config::new(
                folder("x86sim")?,
                needed("x86sim-model")?,
                parsed.value("x86sim-os"),
            )?)
        } else {
            if parsed.value("x86sim-model").is_some() || parsed.value("x86sim-os").is_some() {
                return Err("Use --x86sim to select a simulator worker.".into());
            }
            Source::Android(needed("fleet-baseline")?.to_owned())
        };
        let warm = matches!(source, Source::X86Sim(_)) || parsed.has("fleet-worker-warm");
        if warm && idle.is_none() {
            return Err("--fleet-worker-warm requires --fleet-worker-idle (or --idle).".into());
        }
        Ok(Some(Self {
            hub: needed("hub")?.to_owned(),
            state: folder("state-dir")?,
            pool: folder("fleet-worker-pool")?,
            source,
            warm,
            idle,
            warm_pressure: parsed.value("warm-pressure").map_or(
                Ok(PressureLimit::Critical),
                |text| {
                    PressureLimit::parse(text)
                        .ok_or("--warm-pressure expects off, warn or critical")
                },
            )?,
            warm_free_memory: parsed
                .value("warm-free-memory")
                .map_or(Ok(None), free_memory)?,
            allowed: parsed
                .value("allow")
                .map(Allowed::parse)
                .transpose()?
                .unwrap_or_default(),
            adb: parsed.has("fleet-agent-adb"),
            load_limit: limit("load-limit", Some(DEFAULT_LOAD_LIMIT_PERCENT))?,
            memory_limit: limit("memory-limit", None)?,
            max_lease: duration("max-lease")?,
            screen: parsed.has("fleet-agent-screen"),
            json: parsed.has("json"),
        }))
    }

    /// Why a device does not start ahead of a booking now, in a sentence. What the machine does
    /// not say is no reason: the check before every start refuses what it cannot verify.
    pub fn warm_blocker(&self, readings: &Readings) -> Option<String> {
        if (readings.pressure).is_some_and(|level| self.warm_pressure.reached(level)) {
            return Some(
                "The Mac is under memory pressure. The next device starts when that is over."
                    .into(),
            );
        }
        let (least, free) = self.warm_free_memory.zip(readings.free_percent)?;
        (free < least).then(|| {
            format!("Only {free}% of the Mac's memory is free. The next device starts at {least}%.")
        })
    }
}

/// `off`, or a share of the memory such as `20` or `20%`.
fn free_memory(text: &str) -> Result<Option<u8>, String> {
    let text = text.trim();
    if text == "off" {
        return Ok(None);
    }
    let digits = text.strip_suffix('%').unwrap_or(text);
    (digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| digits.parse::<u8>().ok())
        .flatten()
        .filter(|share| (1..=MOST_FREE_MEMORY).contains(share))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "--warm-free-memory expects a percentage from 1 to {MOST_FREE_MEMORY}, such as 20, or off"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(more: &[&str]) -> Result<Option<Options>, String> {
        let mut args = vec![
            "--hub",
            "https://fleet.example.com",
            "--state-dir",
            "/srv/tether/1/daemon",
            "--fleet-worker-pool",
            "/srv/tether/pool",
            "--fleet-baseline",
            "pixel@1",
        ];
        args.extend(more);
        Options::parse(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn a_worker_reads_its_options_and_their_defaults() {
        let plain = parse(&[]).unwrap().unwrap();
        assert_eq!(plain.load_limit, Some(80));
        assert_eq!(
            (plain.memory_limit, plain.max_lease, plain.idle),
            (None, None, None)
        );
        assert!(!plain.warm && !plain.adb && !plain.screen);
        assert_eq!(
            (plain.warm_pressure, plain.warm_free_memory),
            (PressureLimit::Critical, None)
        );
        let full = parse(&[
            "--fleet-worker-warm",
            "--idle",
            "30m",
            "--load-limit",
            "off",
            "--memory-limit",
            "90%",
            "--warm-pressure",
            "warn",
            "--warm-free-memory",
            "20%",
            "--max-lease",
            "2h",
            "--allow",
            "install_app",
            "--fleet-agent-adb",
            "--fleet-agent-screen",
            "--json",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(full.idle, Some(Duration::from_secs(1800)));
        assert_eq!((full.load_limit, full.memory_limit), (None, Some(90)));
        assert_eq!(
            (full.warm_pressure, full.warm_free_memory),
            (PressureLimit::Warn, Some(20))
        );
        assert_eq!(full.max_lease, Some(Duration::from_secs(7200)));
        assert_eq!(full.allowed, Allowed::parse("install_app").unwrap());
        assert!(full.warm && full.json && full.adb && full.screen);
        assert_eq!(parse(&["--help"]).unwrap(), None);
        assert_eq!(parse(&["-h"]).unwrap(), None);
    }

    #[test]
    fn a_device_starts_ahead_only_with_the_memory_it_was_told_to_leave() {
        let options = |more: &[&str]| parse(more).unwrap().unwrap();
        let readings = |pressure, free_percent| Readings {
            pressure,
            free_percent,
            ..Readings::default()
        };
        let plain = options(&[]);
        assert_eq!(plain.warm_blocker(&readings(Some(2), Some(1))), None);
        assert!(plain.warm_blocker(&readings(Some(4), None)).is_some());
        let strict = options(&["--warm-pressure", "warn", "--warm-free-memory", "20"]);
        assert!(strict.warm_blocker(&readings(Some(2), Some(90))).is_some());
        let few = strict.warm_blocker(&readings(Some(1), Some(19))).unwrap();
        assert!(few.contains("19%") && few.contains("20%"), "{few}");
        assert_eq!(strict.warm_blocker(&readings(Some(1), Some(20))), None);
        assert_eq!(strict.warm_blocker(&Readings::default()), None);
    }

    #[test]
    fn what_cannot_work_is_refused_before_anything_starts() {
        for (args, said) in [
            (&["--fleet-worker-warm"][..], "requires --fleet-worker-idle"),
            (&["--idle", "1m", "--fleet-worker-idle", "1m"], "not both"),
            (&["--idle", "soon"], "--idle expects a duration"),
            (
                &["--load-limit", "120"],
                "--load-limit expects a percentage",
            ),
            (
                &["--memory-limit", "0"],
                "--memory-limit expects a percentage",
            ),
            (&["--warm-pressure", "warning"], "off, warn or critical"),
            (&["--warm-free-memory", "91"], "from 1 to 90"),
            (&["--warm-free-memory", "+5"], "from 1 to 90"),
            (&["--max-lease", "1"], "--max-lease expects a duration"),
            (&["--allow", "Install"], "--allow expects tool names"),
            (&["--state-dir", "here"], "absolute path"),
            (&["--hub", ""], "needs --hub"),
            (&["extra"], "takes no argument"),
            (&["--fleet-simulator", "x"], "unknown option"),
            // This machine has neither for its device.
            (&["--fleet-agent-files"], "unknown option"),
            (&["--fleet-agent-ports"], "unknown option"),
        ] {
            let error = parse(args).unwrap_err();
            assert!(error.contains(said), "{args:?}: {error}");
        }
        let needed = [
            ("--hub", "https://fleet.example.com"),
            ("--state-dir", "/srv/tether/1/daemon"),
            ("--fleet-worker-pool", "/srv/tether/pool"),
            ("--fleet-baseline", "pixel@1"),
        ];
        for (missing, _) in needed {
            let args = needed
                .iter()
                .filter(|(name, _)| *name != missing)
                .flat_map(|(name, value)| [(*name).to_owned(), (*value).to_owned()])
                .collect::<Vec<_>>();
            assert_eq!(
                Options::parse(&args).unwrap_err(),
                format!("worker serve needs {missing}.")
            );
        }
    }

    #[test]
    fn the_help_names_every_option_and_its_default() {
        let help = help();
        for option in OPTIONS {
            assert!(help.contains(&format!("--{}", option.long)));
        }
        assert!(help.contains(&format!("(default {DEFAULT_LOAD_LIMIT_PERCENT})")));
    }
}
