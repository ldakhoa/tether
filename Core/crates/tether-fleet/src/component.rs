//! `tether-fleet component`: the iOS runtimes and Android images of this Mac, for the person at
//! it. The work is `tether-components`', which a hub's administrators reach through the Mac's
//! hub link; both take turns on the same locks.

use std::io::IsTerminal;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tether_components::{
    Cancel, Component, DEFAULT_LIMIT_SECONDS, Done, Install, LicenceBy, Manager, Outcome, Phase,
    Platform, Progress, Reason, Refusal, Tools, parse_limit, state_folder,
};
use tether_fleet_client::problem::exit_status;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_hub_link::components::code;

const HELP: &str = "Usage: tether-fleet component <command> [options] [--json]

  list [--platform ios|android]    Installed iOS runtimes and Android images, and what uses them
  install ios <version>            Download and install an iOS runtime, such as 26.0
  install android <level>          Download and install an Android image, such as 35
      --tag <tag>                  default, google_apis (used without this option),
                                   google_apis_playstore, aosp_atd or google_atd
      --timeout <time>             5m to 6h, waiting included (default 20m)
      --accept-android-licenses    Accept the licenses the image asks for
  remove ios <version>
  remove android <level> [--tag <tag>]
                                   Remove one that Tether installed and no device uses
      --dry-run                    Say what would happen and change nothing
      --yes                        Remove it

Only one installation per platform runs at a time on a Mac. See docs/fleet-macs.md.";

static CANCEL: OnceLock<Cancel> = OnceLock::new();

extern "C" fn on_signal(_: libc::c_int) {
    // Reading a set OnceLock and storing an atomic are async-signal-safe.
    if let Some(cancel) = CANCEL.get() {
        cancel.set();
    }
}

/// Stop the local tool on Ctrl-C or SIGTERM, so nothing goes on without Tether.
pub(crate) fn cancel_on_signals() -> &'static Cancel {
    let cancel = CANCEL.get_or_init(Cancel::default);
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: see the handler.
    unsafe {
        libc::signal(libc::SIGHUP, handler);
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
    cancel
}

#[derive(Default)]
struct Options {
    json: bool,
    accept: bool,
    dry_run: bool,
    yes: bool,
    platform: Option<Platform>,
    tag: Option<String>,
    limit: Option<u64>,
}

fn platform(word: &str) -> Result<Platform, String> {
    Platform::parse(word).ok_or_else(|| "Give the platform as ios or android.".into())
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut options = Options::default();
    let mut words = Vec::new();
    let mut used = Vec::new();
    let mut rest = args.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (word, None),
        };
        let mut value = || {
            inline
                .or_else(|| rest.next())
                .ok_or_else(|| format!("{name} needs a value."))
        };
        match name {
            "--platform" => options.platform = Some(platform(value()?)?),
            "--tag" => options.tag = Some(value()?.to_owned()),
            "--timeout" => {
                options.limit = Some(
                    parse_limit(value()?)
                        .ok_or("--timeout takes a time from 5m to 6h, such as 20m or 2h.")?,
                );
            }
            "--json" | "--accept-android-licenses" | "--dry-run" | "--yes" | "--help"
                if inline.is_some() =>
            {
                return Err(format!("{name} takes no value."));
            }
            "--json" => options.json = true,
            "--accept-android-licenses" => options.accept = true,
            "--dry-run" => options.dry_run = true,
            "--yes" => options.yes = true,
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(exit::OK);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown option {flag}.\n\n{HELP}"));
            }
            word => {
                words.push(word);
                continue;
            }
        }
        used.push(name);
    }
    let allowed: &[&str] = match words.get(1) {
        Some(&"list") => &["--platform"],
        Some(&"install") => &["--tag", "--timeout", "--accept-android-licenses"],
        Some(&"remove") => &["--tag", "--dry-run", "--yes"],
        _ => return Err(HELP.into()),
    };
    if let Some(other) = used
        .iter()
        .find(|name| **name != "--json" && !allowed.contains(name))
    {
        return Err(format!("component {} takes no {other}.", words[1]));
    }
    let manager = || {
        let folder = state_folder().ok_or("Set HOME to an absolute folder.")?;
        Ok::<_, String>(Manager::new(Tools::locate(), folder))
    };
    match words[1..] {
        ["list"] => list(&manager()?, &options),
        [command @ ("install" | "remove"), name, version] => {
            let platform = platform(name)?;
            let Ok(component) = Component::parse(platform, version, options.tag.as_deref()) else {
                return Err(match platform {
                    Platform::Ios => "Give an iOS version such as 26.0, and no --tag.".into(),
                    Platform::Android => "Give an Android API level such as 35, and a --tag \
                                          from tether-fleet component --help."
                        .into(),
                });
            };
            if options.accept && platform == Platform::Ios {
                return Err("--accept-android-licenses is for android.".into());
            }
            if command == "install" {
                install(&manager()?, &component, &options)
            } else {
                remove(&manager()?, &component, &options)
            }
        }
        _ => Err(HELP.into()),
    }
}

fn list(manager: &Manager, options: &Options) -> Result<i32, String> {
    let platforms = options
        .platform
        .map_or_else(|| Platform::ALL.to_vec(), |platform| vec![platform]);
    let mut rows = Vec::new();
    let mut unavailable = Vec::new();
    for platform in platforms {
        match manager.list(platform, &Cancel::default()) {
            Ok(found) => rows.extend(found),
            Err(refusal) => unavailable.push((platform, refusal)),
        }
    }
    // Asked for one platform, its missing tools are the answer; asked for both, one may lack.
    let failed = unavailable.first().filter(|_| rows.is_empty());
    let status = failed.map_or(exit::OK, |(_, refusal)| exit_status(code(refusal.reason)));
    if options.json {
        let missing: Vec<Value> = unavailable
            .iter()
            .map(|(platform, refusal)| {
                let mut object = problem(refusal);
                object.insert("platform".into(), json!(platform));
                Value::Object(object)
            })
            .collect();
        if let Some((_, refusal)) = failed {
            let mut object = problem(refusal);
            object.insert("exitStatus".into(), json!(status));
            object.insert("unavailable".into(), json!(missing));
            eprintln!("{}", Value::Object(object));
        } else {
            print_json(&json!({"components": rows, "unavailable": missing}));
        }
    } else {
        for row in &rows {
            println!("{row}");
        }
        for (platform, refusal) in &unavailable {
            eprintln!("{}: {}", platform.as_str(), refusal.message());
        }
        if rows.is_empty() && unavailable.is_empty() {
            println!("Nothing is installed.");
        }
    }
    Ok(status)
}

/// The code, the sentence and the facts of a refusal, named as every fleet command names them.
fn problem(refusal: &Refusal) -> Map<String, Value> {
    let code = code(refusal.reason);
    let facts = json!({
        "code": code.word(),
        "message": refusal.message(),
        "retryable": code.retryable(),
        "missing_bytes": refusal.missing_bytes,
        "licence": refusal.licence,
        "devices": refusal.devices,
    });
    let Value::Object(mut facts) = facts else {
        return Map::new();
    };
    facts.retain(|_, value| !value.is_null());
    facts
}

fn install(manager: &Manager, component: &Component, options: &Options) -> Result<i32, String> {
    let cancel = cancel_on_signals();
    let limit = Duration::from_secs(options.limit.unwrap_or(DEFAULT_LIMIT_SECONDS));
    let request = Install {
        limit,
        accept_licences: options.accept.then_some(LicenceBy::Command),
        cancel,
        for_booking: false,
    };
    let terminal = std::io::stderr().is_terminal();
    let mut last: Option<Progress> = None;
    let quiet = options.json;
    let mut show = |now: Progress| {
        // With --json, standard error is for the one object of a failure.
        if quiet {
            return;
        }
        // Every percent on a terminal; every ten in a log.
        let step = |progress: Progress| {
            let percent = progress.percent.unwrap_or(0);
            (
                progress.phase,
                if terminal { percent } else { percent / 10 },
            )
        };
        if last.is_some_and(|last| step(last) == step(now)) {
            return;
        }
        last = Some(now);
        let doing = match now.phase {
            Phase::Waiting => "Waiting for another installation on this Mac",
            Phase::Joined => "Already being installed; waiting for it",
            Phase::Downloading => "Downloading",
            Phase::Installing => "Installing",
            Phase::Removing | Phase::Unknown => "Working",
        };
        match now.percent {
            Some(percent) => eprintln!("{component}: {doing}, {percent}%"),
            None => eprintln!("{component}: {doing}"),
        }
    };
    let result = manager.install(component, None, &request, &mut show);
    answer(component, &result, options, |done| match done.outcome {
        Outcome::AlreadyInstalled => format!("{component} is already installed."),
        _ if done.joined => format!("{component} is installed (by another request)."),
        _ => {
            let mut text = format!("{component} is installed.");
            if !done.licences.is_empty() {
                text += &format!(" Accepted: {}.", done.licences.join(", "));
            }
            text
        }
    })
}

fn remove(manager: &Manager, component: &Component, options: &Options) -> Result<i32, String> {
    if !options.yes && !options.dry_run {
        return Err(format!(
            "Removing {component} cannot be undone, only installed again. Look first with \
             --dry-run, then repeat with --yes."
        ));
    }
    // Control-C ends this command alone: a removal that has begun runs to its end.
    let never = Cancel::default();
    let result = manager.remove(component, None, options.dry_run, &never, &mut |_| {
        if !options.json {
            eprintln!("{component}: Removing");
        }
    });
    answer(component, &result, options, |done| {
        let kept = match component.platform() {
            Platform::Ios => {
                "macOS may keep caches made for it and deletes those itself when it needs space."
            }
            Platform::Android => "The SDK keeps the licenses you accepted.",
        };
        match done.outcome {
            Outcome::NotInstalled => format!("{component} is not installed."),
            Outcome::WouldRemove => {
                format!("{component} would be removed. {kept} Nothing was changed.")
            }
            _ => format!("{component} is removed. {kept}"),
        }
    })
}

fn answer(
    component: &Component,
    result: &Result<Done, Refusal>,
    options: &Options,
    say: impl Fn(&Done) -> String,
) -> Result<i32, String> {
    let refusal = match result {
        Ok(done) => {
            if options.json {
                let mut object = match json!(done) {
                    Value::Object(facts) => facts,
                    _ => Map::new(),
                };
                object.insert("component".into(), json!(component.key()));
                object.insert("message".into(), json!(say(done)));
                print_json(&Value::Object(object));
            } else {
                println!("{}", say(done));
            }
            return Ok(exit::OK);
        }
        Err(refusal) => refusal,
    };
    let code = code(refusal.reason);
    let status = exit_status(code);
    if options.json {
        let mut object = problem(refusal);
        let result = if refusal.started { "failed" } else { "refused" };
        object.insert("component".into(), json!(component.key()));
        object.insert("result".into(), json!(result));
        object.insert("exitStatus".into(), json!(status));
        eprintln!("{}", Value::Object(object));
        return Ok(status);
    }
    eprintln!("tether-fleet: {}", refusal.message());
    eprintln!("Code: {}", code.word());
    let logged = matches!(refusal.reason, Reason::InstallFailed | Reason::RemoveFailed);
    if let (true, Some(folder)) = (logged, state_folder()) {
        let platform = component.platform().as_str();
        eprintln!("Log: {}", folder.join(format!("{platform}.log")).display());
    }
    Ok(status)
}
