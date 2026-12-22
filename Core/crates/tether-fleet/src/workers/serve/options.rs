//! What `tether-fleet worker serve` was started with. The first group are the arguments
//! `tether-fleet worker run` gives every worker, with the names `tether serve` has for them.
use std::path::PathBuf;
use std::time::Duration;

use tether_fleet_client::spec::{self, Opt};
use tether_hub_link::admission::parse_load_limit;
use tether_hub_link::protocol::DEFAULT_LOAD_LIMIT_PERCENT;
use tether_hub_link::sessions::parse_grace;

use super::approvals::Allowed;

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
        "allow",
        "tools",
        "What agents may do without being asked, such as install_app,clear_app_data, or all. \
         Nobody can answer here: everything else that needs approval is refused.",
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

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub hub: String,
    pub state: PathBuf,
    pub pool: PathBuf,
    pub baseline: String,
    pub warm: bool,
    pub idle: Option<Duration>,
    pub allowed: Allowed,
    pub load_limit: Option<u32>,
    pub memory_limit: Option<u32>,
    pub max_lease: Option<Duration>,
    pub json: bool,
}

pub fn help() -> String {
    let mut text = String::from(
        "Usage: tether-fleet worker serve --hub <origin> --state-dir <path> \
         --fleet-worker-pool <path>\n       --fleet-baseline <name@version> [options]\n\n\
         Makes one Android device from a baseline, joins the hub, gives the device to one agent, \
         deletes it\nand ends. tether-fleet worker run starts one for each slot of a workers file \
         and keeps them ready.\n",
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
        let warm = parsed.has("fleet-worker-warm");
        if warm && idle.is_none() {
            return Err("--fleet-worker-warm requires --fleet-worker-idle (or --idle).".into());
        }
        Ok(Some(Self {
            hub: needed("hub")?.to_owned(),
            state: folder("state-dir")?,
            pool: folder("fleet-worker-pool")?,
            baseline: needed("fleet-baseline")?.to_owned(),
            warm,
            idle,
            allowed: parsed
                .value("allow")
                .map(Allowed::parse)
                .transpose()?
                .unwrap_or_default(),
            load_limit: limit("load-limit", Some(DEFAULT_LOAD_LIMIT_PERCENT))?,
            memory_limit: limit("memory-limit", None)?,
            max_lease: duration("max-lease")?,
            json: parsed.has("json"),
        }))
    }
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
        assert!(!plain.warm);
        let full = parse(&[
            "--fleet-worker-warm",
            "--idle",
            "30m",
            "--load-limit",
            "off",
            "--memory-limit",
            "90%",
            "--max-lease",
            "2h",
            "--allow",
            "install_app",
            "--json",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(full.idle, Some(Duration::from_secs(1800)));
        assert_eq!((full.load_limit, full.memory_limit), (None, Some(90)));
        assert_eq!(full.max_lease, Some(Duration::from_secs(7200)));
        assert_eq!(full.allowed, Allowed::parse("install_app").unwrap());
        assert!(full.warm && full.json);
        assert_eq!(parse(&["--help"]).unwrap(), None);
        assert_eq!(parse(&["-h"]).unwrap(), None);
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
            (&["--max-lease", "1"], "--max-lease expects a duration"),
            (&["--allow", "Install"], "--allow expects tool names"),
            (&["--state-dir", "here"], "absolute path"),
            (&["--hub", ""], "needs --hub"),
            (&["extra"], "takes no argument"),
            (&["--fleet-simulator", "x"], "unknown option"),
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
