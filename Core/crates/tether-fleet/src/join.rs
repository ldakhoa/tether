//! `tether-fleet join`: puts a Linux machine, or a Windows PC through WSL 2, in a fleet. It takes the
//! link an administrator got from Add computer, asks which Android to lend and what else is allowed, then
//! writes what `tether-fleet worker` needs and runs it, as a service or in this terminal
//! (docs/fleet-disposable-workers.md). A Mac joins with `tether join`.
//!
//! Each link is one entry of the hub and one device at a time. Run with another link, the machine
//! lends one more; run without one, it changes what it lends.

mod cleanup;
mod live;
mod record;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tether_android_host::sdk::SystemImage;
use tether_fleet_client::joining::Joined;
use tether_fleet_client::menu::{Menu, Row};
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::switches::{self, Switch};
use tether_hub_link::baseline::{Baseline, MISSING, Platform, auto};
use tether_hub_link::lease::Feature;
use tether_hub_link::mac_join::Link;
use tether_service::files;

use crate::doctor::{Check, Status};
use crate::workers::config::MAX_SLOTS;
use crate::workers::recover::Leaving;
use crate::workers::store::{self, DirLock};
use record::{Choice, Device, Folder, Record};

const HELP: &str =
    "Usage: tether-fleet join ['<link>'] [--android <versions>] [--allow <words>|none]
                         [--foreground] [--yes] [--json]
       tether-fleet join status [--json]
       tether-fleet join leave [--yes] [--json]
Lend Android emulators of this Linux machine, or of this Windows PC through WSL 2, to a fleet. The
link comes from Add computer on the fleet page, or from tether hub host add on the hub's computer, and
works once. Another link lends one more device at the same time; without a link the settings change.
  --android 35,36   The installed versions of Android to lend, by API level (first: the newest)
  --allow <words>   What else is allowed: installs, screen, adb, updates, or none (first: installs)
  --foreground      Run in this terminal instead of as a service
  --yes             Ask nothing
On a Mac use tether join.";

const AT_LOGIN: &str = "Keep running in the background";
/// Memory in GB that is left to the machine. In WSL Windows has its own beside it.
const RESERVE_GB: f64 = 2.0;
const ANDROID_GB: f64 = 4.0;
/// Below this much free disk no device starts.
const FREE_DISK_GB: f64 = 10.0;
/// How long the first device gets to start before the command stops watching.
const READY_WITHIN: u32 = 120;
const POLL: u32 = 2;

/// What a switch turns on in the workers file.
enum Gives {
    Tool(&'static str),
    Offer(Feature),
    Updates,
}

/// What the person may allow beside using the devices, which are deleted after each use.
const ALLOWED: [Switch<Gives>; 4] = [
    Switch {
        word: "installs",
        label: "Install apps",
        detail: "(deleted with the device after each use)",
        gives: Gives::Tool("install_app"),
        needs_first: false,
    },
    Switch {
        word: "screen",
        label: "Agents' own programs can watch and touch them live",
        detail: "",
        gives: Gives::Offer(Feature::Screen),
        needs_first: false,
    },
    Switch {
        word: "adb",
        label: "Agents can use adb",
        detail: "(the devices then have no network)",
        gives: Gives::Offer(Feature::Adb),
        needs_first: false,
    },
    Switch {
        word: "updates",
        label: "Let hub administrators update Tether",
        detail: "(restarts the workers service)",
        gives: Gives::Updates,
        needs_first: false,
    },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Verb {
    #[default]
    Join,
    Status,
    Leave,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Request {
    verb: Verb,
    link: Option<String>,
    android: Option<String>,
    allow: Option<Vec<String>>,
    foreground: bool,
    yes: bool,
    json: bool,
}

impl Request {
    /// Reads the words after `join`.
    fn parse(words: &[String]) -> Result<Self, String> {
        let mut request = Self::default();
        let mut plain = Vec::new();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let (flag, inline) = match word.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
                _ => (word.as_str(), None),
            };
            let takes_value = matches!(flag, "--android" | "--allow");
            if inline.is_some() && !takes_value {
                return Err(format!("join has no option {word}.\n\n{HELP}"));
            }
            let mut value = || {
                (inline.clone().or_else(|| words.next().cloned()))
                    .ok_or_else(|| format!("{flag} needs a value.\n\n{HELP}"))
            };
            match flag {
                "--android" => request.android = Some(value()?),
                "--allow" => request.allow = Some(switches::parse(&ALLOWED, &value()?)?),
                "--foreground" => request.foreground = true,
                "--yes" => request.yes = true,
                "--json" => request.json = true,
                _ if flag.starts_with('-') => {
                    return Err(format!("join has no option {flag}.\n\n{HELP}"));
                }
                _ => plain.push(word.clone()),
            }
        }
        match plain.as_slice() {
            [] => {}
            [word] if word == "status" => request.verb = Verb::Status,
            [word] if word == "leave" => request.verb = Verb::Leave,
            [link] if Link::parse(link).is_some() => request.link = Some(link.clone()),
            [_] => return Err(NO_LINK.into()),
            _ => return Err(HELP.into()),
        }
        let only_verb = Self {
            verb: request.verb,
            yes: request.yes && request.verb == Verb::Leave,
            json: request.json,
            ..Self::default()
        };
        if request.verb != Verb::Join && request != only_verb {
            return Err(HELP.into());
        }
        Ok(request)
    }
}

const NO_LINK: &str = "This is not a link that adds a computer. Copy the whole command that Add computer on the fleet page shows, with its quotes.";

/// Why the command ended, with its exit status.
#[derive(Debug)]
struct Failure {
    status: i32,
    message: String,
}

fn failed(message: impl Into<String>) -> Failure {
    Failure {
        status: exit::FAILED,
        message: message.into(),
    }
}

fn usage(message: impl Into<String>) -> Failure {
    Failure {
        status: exit::USAGE,
        message: message.into(),
    }
}

/// Runs the words after `tether-fleet join`.
pub fn run(words: &[String]) -> i32 {
    if words.iter().any(|word| word == "--help" || word == "-h") {
        println!("{HELP}");
        return exit::OK;
    }
    let done = Request::parse(words)
        .map_err(usage)
        .and_then(|request| live::run(&request));
    done.unwrap_or_else(|failure| {
        eprintln!("tether-fleet: {}", failure.message);
        failure.status
    })
}

/// Whoever is at the terminal.
trait Person {
    fn here(&self) -> bool;
    /// The link, typed or pasted.
    fn link(&self) -> Option<String>;
    /// The menu as it was answered; None when they cancelled.
    fn choose(&self, menu: Menu) -> Result<Option<Menu>, String>;
    fn confirm(&self, question: &str) -> Option<bool>;
}

/// The service that runs the workers.
trait Service {
    /// Why no service can run here.
    fn missing(&self) -> Option<String>;
    /// The workers file of the installed one, and whether it runs.
    fn installed(&self) -> Option<(PathBuf, bool)>;
    /// Installs it, or starts it anew. Answers with what only the person can still do.
    fn install(&self, workers: &Path) -> Result<Vec<String>, String>;
    fn remove(&self) -> Result<(), String>;
}

type Work<'a> = dyn Fn(&[&str]) -> Result<(bool, Value), String> + 'a;

/// This machine, or a test's stand-in for it.
struct World<'a> {
    folder: Folder,
    /// The lines of `doctor android --serve`.
    checks: &'a dyn Fn() -> Vec<Check>,
    /// The system images a phone can start from, the best first. A recipe names whole API levels
    /// only, so `android-36.1` is not among them.
    images: Vec<SystemImage>,
    memory_gb: Option<f64>,
    exchange: &'a dyn Fn(&Link) -> Result<Joined, String>,
    person: &'a dyn Person,
    service: &'a dyn Service,
    check_updates: &'a dyn Fn() -> Result<(), String>,
    /// Runs `tether-fleet worker <words> --json`: whether it succeeded, and what it printed.
    worker: &'a Work<'a>,
    /// Apply cleanup to the checked joined pool without reopening the workers file.
    empty: &'a dyn Fn(&Leaving<'_>) -> Result<Value, String>,
    /// Runs the workers here until they are stopped.
    run_here: &'a dyn Fn(&Path) -> Result<i32, String>,
    pause: &'a dyn Fn(Duration),
}

impl World<'_> {
    fn run(&self, request: &Request) -> Result<i32, Failure> {
        // A join must not replace a slot or token during a committed leave.
        let guard = if request.verb == Verb::Status {
            None
        } else {
            cleanup::lock(&self.folder).map_err(failed)?
        };
        let pending = cleanup::Pending::load(&self.folder).map_err(failed)?;
        if pending.is_some() && request.verb != Verb::Leave {
            return Err(failed(
                "This machine is leaving the fleet. Finish with tether-fleet join leave.",
            ));
        }
        match request.verb {
            Verb::Join => self.join(request, guard),
            Verb::Status => self.status(request.json),
            Verb::Leave => self.leave(request.yes, request.json, pending),
        }
    }

    /// Runs `tether-fleet worker <verb>` on this machine's file.
    fn work(&self, verb: &str) -> Result<(bool, Value), String> {
        let file = self.folder.workers();
        (self.worker)(&[verb, files::text(&file)?])
    }

    /// What the supervisor says; nothing before there is one.
    fn workers(&self) -> Value {
        if !self.folder.workers().is_file() || !self.folder.pool().is_dir() {
            return Value::Null;
        }
        self.work("status").map_or(Value::Null, |(_, said)| said)
    }

    fn is_served(&self) -> bool {
        self.service.installed().is_some_and(|(_, runs)| runs)
    }

    /// Refuses to work beside workers that this command did not set up, or that run in a terminal.
    fn check_alone(&self) -> Result<(), Failure> {
        if let Some((file, _)) = self.service.installed()
            && file != self.folder.workers()
        {
            return Err(failed(format!(
                "This machine already lends devices with the workers file {}. Change that file, or remove its service first: tether-fleet service remove workers.",
                file.display()
            )));
        }
        if !self.is_served() && self.workers()["running"] == true {
            return Err(failed(
                "tether-fleet join runs in a terminal on this machine. Stop it there with Control-C first.",
            ));
        }
        Ok(())
    }

    /// The link to use, or none when this machine has joined and only changes.
    fn link(&self, request: &Request, record: Option<&Record>) -> Result<Option<Link>, Failure> {
        let given = match (&request.link, record) {
            (Some(link), _) => Some(link.clone()),
            (None, Some(_)) => return Ok(None),
            (None, None) if self.person.here() && !request.yes => self.person.link(),
            (None, None) => None,
        };
        let Some(given) = given.filter(|given| !given.trim().is_empty()) else {
            return Err(usage(
                "This machine has not joined a fleet yet. An administrator opens Settings ▸ Hub on the fleet page and chooses Add computer, or runs tether hub host add <name> on the hub's computer. Run the command shown there.",
            ));
        };
        let given = given.trim();
        // People copy the whole command, and maybe the one for a Mac.
        let given = ["tether-fleet join ", "tether join "]
            .iter()
            .find_map(|command| given.strip_prefix(command))
            .unwrap_or(given);
        let link = Link::parse(given).ok_or_else(|| usage(NO_LINK))?;
        if let Some(record) = record
            && record.hub != link.origin
        {
            return Err(failed(format!(
                "This machine has joined the fleet at {}. Leave it first with tether-fleet join leave, then use the link.",
                record.hub
            )));
        }
        Ok(Some(link))
    }

    /// Refuses a change that would leave nothing to lend. Anything else that is wrong with the
    /// machine is said later and stops no change, which may withdraw what was allowed.
    fn check_images(&self) -> Result<(), Failure> {
        if self.images.is_empty() {
            return Err(failed(format!(
                "{} Nothing was changed. tether-fleet join leave ends the lending.",
                no_image()
            )));
        }
        Ok(())
    }

    /// An unattended rerun must not replace a saved package with the newest image
    /// or spread the remaining image over the slots of a missing one.
    fn check_saved_images(&self, choice: &Choice, adding: bool) -> Result<(), Failure> {
        let missing = choice
            .android
            .iter()
            .find(|package| !self.images.iter().any(|image| image.package() == **package));
        let why = match missing {
            Some(package) => format!("The saved Android image {package:?} is no longer installed."),
            None if choice.android.is_empty() => "No Android image was saved.".to_owned(),
            None => return Ok(()),
        };
        let service = if self.is_served() {
            "The workers service is still running with its previous settings and permissions."
        } else {
            "No service was started. The previous settings and permissions are unchanged."
        };
        let link = if adding {
            " The link was not used."
        } else {
            ""
        };
        Err(failed(format!(
            "{why} {service}{link} Restore the saved images or select installed versions with --android. To stop lending, use tether-fleet join leave."
        )))
    }

    /// Refuses what could not work, before the link is used.
    fn check_machine(&self, devices: usize) -> Result<(), Failure> {
        let mut problems: Vec<String> = (self.checks)()
            .into_iter()
            .filter(|check| check.status == Status::Fail)
            .map(|check| format!("  - {}", check.message))
            .collect();
        if problems.is_empty() && self.images.is_empty() {
            problems.push(format!("  - {}", no_image()));
        }
        if !problems.is_empty() {
            return Err(failed(format!(
                "This machine cannot run Android emulators yet:\n{}\nThen run the same command again. The link was not used. docs/fleet-disposable-workers.md has every step.",
                problems.join("\n")
            )));
        }
        if devices > usize::from(MAX_SLOTS) {
            return Err(failed(format!(
                "One machine lends at most {MAX_SLOTS} devices at a time. The link was not used."
            )));
        }
        let Some(memory) = self.memory_gb else {
            return Ok(());
        };
        let fits = ((memory - RESERVE_GB) / ANDROID_GB).max(0.0) as usize;
        if devices > fits {
            return Err(failed(format!(
                "{memory:.1} GB of memory are enough for {fits} device(s) at a time, not {devices}: each counts {ANDROID_GB:.0} GB, and {RESERVE_GB:.0} GB are left to the machine. The link was not used. In WSL, memory= under [wsl2] in %UserProfile%\\.wslconfig gives this distribution more."
            )));
        }
        Ok(())
    }

    /// Validate the joined paths, then keep the complete file for comparison. The
    /// worker parser expands defaults and moves some targets out of its target list.
    fn configured(&self, record: Option<&Record>) -> Result<Option<Value>, Failure> {
        let Some((_, bytes)) = self.folder.workers_for(record).map_err(failed)? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| failed("Cannot compare the settings in the joined workers file."))
    }

    fn join(&self, request: &Request, guard: Option<DirLock>) -> Result<i32, Failure> {
        let record = Record::load(&self.folder).map_err(failed)?;
        let configured = self.configured(record.as_ref())?;
        let drain = self.folder.drain().map_err(failed)?;
        let asks = !request.yes;
        if asks && (request.json || !self.person.here()) {
            return Err(usage(
                "Nothing was changed: without a terminal, or with --json, there is no list to choose from. Run it again with --yes, and --android and --allow as you need them.",
            ));
        }
        self.check_alone()?;
        let link = self.link(request, record.as_ref())?;
        let devices = record.as_ref().map_or(0, |record| record.devices.len());
        let devices = devices + usize::from(link.is_some());
        if link.is_some() {
            self.check_machine(devices)?;
        } else {
            self.check_images()?;
        }
        if request.yes
            && request.android.is_none()
            && let Some(saved) = &record
        {
            self.check_saved_images(&saved.choice, link.is_some())?;
        }
        let no_service = self.service.missing();
        let before = record.as_ref().map_or_else(
            || Choice {
                android: (self.images.first().map(SystemImage::package))
                    .into_iter()
                    .collect(),
                allowed: vec!["installs".into()],
                at_login: no_service.is_none(),
            },
            |record| record.choice.clone(),
        );
        let mut choice = self.over(request, before, devices).map_err(usage)?;
        if let Some(why) = &no_service
            && !request.foreground
        {
            if !asks {
                return Err(failed(format!(
                    "{why} The link was not used. --foreground runs it in this terminal."
                )));
            }
            eprintln!("Note: {why} Until then it runs in this terminal.");
            choice.at_login = false;
        }
        if asks {
            let hub = (link.as_ref().map(|link| &link.origin))
                .or(record.as_ref().map(|record| &record.hub))
                .map_or("", String::as_str);
            let offers_service = no_service.is_none() && !request.foreground;
            let Some(chosen) = self.ask(hub, choice, devices, offers_service)? else {
                println!("Nothing was changed.");
                return Ok(exit::OK);
            };
            choice = chosen;
        }
        if choice.allowed.iter().any(|word| word == "updates") {
            if !choice.at_login {
                return Err(usage(
                    "Updates from the hub need the workers service. Keep it running in the background, or leave updates out of --allow.",
                ));
            }
            (self.check_updates)().map_err(failed)?;
        }
        // An older join could stop after saving a different Android choice or
        // permission. Compare every target and setting before skipping a restart.
        if let Some(record) = &record
            && link.is_none()
            && record.choice == choice
            && !record.restart_pending
            && choice.at_login
            && let Some(saved) = &configured
            && self
                .configuration(record, false)
                .is_ok_and(|expected| expected == *saved)
            && drain.is_none()
            && self.is_served()
        {
            let workers = self.workers();
            if workers["running"] == true && slots(&workers).count() == devices {
                self.say(record, &[], request.json, &workers);
                return Ok(exit::OK);
            }
        }
        if asks && !self.may_interrupt()? {
            println!("Nothing was changed.");
            return Ok(exit::OK);
        }
        // Don't create a folder for a declined or invalid first join. Someone else
        // may have finished joining while we were checking the machine or asking.
        self.check_alone()?;
        let _guard = if let Some(guard) = guard {
            guard
        } else {
            files::private_folder(&self.folder.0).map_err(failed)?;
            cleanup::lock(&self.folder)
                .map_err(failed)?
                .ok_or_else(|| failed("Cannot lock the new join folder."))?
        };
        if cleanup::Pending::load(&self.folder)
            .map_err(failed)?
            .is_some()
            || Record::load(&self.folder).map_err(failed)? != record
            || self.configured(record.as_ref())? != configured
        {
            return Err(failed(
                "The joined files changed during setup. Check tether-fleet join status and try again.",
            ));
        }
        let old = record
            .as_ref()
            .map(|r| (r.choice.clone(), r.restart_pending));
        let mut record = self.enroll(link.as_ref(), record, choice)?;
        let started = self.start(&record, link.is_some(), request.json).map_err(|problem| {
            // What ran before goes on, so `status` has to tell what that allows.
            if let Some((choice, restart_pending)) = old {
                record.choice = choice;
                record.restart_pending = restart_pending;
            }
            let kept = record.save(&self.folder);
            let kept = kept.err().map(|error| format!("\n{error}")).unwrap_or_default();
            failed(format!(
                "{problem}{kept}\nThis machine keeps its place in the fleet. Once that is solved, run tether-fleet join again without the link."
            ))
        })?;
        if record.restart_pending {
            record.restart_pending = false;
            record.save(&self.folder).map_err(failed)?;
        }
        // A drained service can start without lending. Only reopen after the new
        // service has come up. A foreground supervisor runs here until it stops.
        if let Some(drain) = &drain {
            drain.resume().map_err(failed)?;
        }
        let Some(notes) = started else {
            eprintln!(
                "Lending to {}. Control-C ends it; tether-fleet join starts it again.",
                record.hub
            );
            let result = (self.run_here)(&self.folder.workers());
            if result != Ok(exit::OK)
                && let Some(drain) = drain
            {
                drain.restore().map_err(failed)?;
            }
            return result.map_err(failed);
        };
        if !request.json {
            self.wait_for_a_device();
        }
        self.say(&record, &notes, request.json, &self.workers());
        Ok(exit::OK)
    }

    /// `choice` with what the options say, and with images that are still installed.
    fn over(&self, request: &Request, choice: Choice, devices: usize) -> Result<Choice, String> {
        let mut android = match &request.android {
            Some(versions) => (versions.split(','))
                .map(|version| self.image(version.trim()).map(SystemImage::package))
                .collect::<Result<Vec<_>, _>>()?,
            None => (choice.android.into_iter())
                .filter(|package| self.images.iter().any(|image| image.package() == *package))
                .collect(),
        };
        // The guided menu starts on the newest image if none of the previous ones remain.
        let mut seen = std::collections::BTreeSet::new();
        android.retain(|package| seen.insert(package.clone()));
        if android.is_empty() {
            android.extend(self.images.first().map(SystemImage::package));
        }
        if android.len() > devices {
            return Err(format!(
                "This machine lends {devices} device(s) at a time, so choose at most as many versions of Android. Another link adds a device."
            ));
        }
        Ok(Choice {
            android,
            allowed: request.allow.clone().unwrap_or(choice.allowed),
            at_login: choice.at_login && !request.foreground,
        })
    }

    /// The best installed image of an API level such as 35.
    fn image(&self, version: &str) -> Result<&SystemImage, String> {
        (self.images.iter())
            .find(|image| level(image) == version)
            .ok_or_else(|| {
                let mut installed: Vec<&str> = self.images.iter().map(level).collect();
                installed.dedup();
                format!(
                    "No system image of API {version} is installed. Installed: {}.",
                    installed.join(", ")
                )
            })
    }

    /// Shows the lists and reads them back.
    fn ask(
        &self,
        hub: &str,
        choice: Choice,
        devices: usize,
        offers_service: bool,
    ) -> Result<Option<Choice>, Failure> {
        eprintln!(
            "Everyone in the fleet at {hub} can borrow {} at a time, without asking you. Each starts empty and is deleted after its use.",
            emulators(devices)
        );
        let rows = (self.images.iter())
            .map(|image| Row {
                label: android(image.api),
                detail: format!("API {}, {}", level(image), kind(image)),
                on: choice.android.contains(&image.package()),
                needs: None,
            })
            .collect();
        // The last permission needs the service. Turning the service off clears it.
        let switches = if offers_service {
            &ALLOWED[..]
        } else {
            &ALLOWED[..ALLOWED.len() - 1]
        };
        let mut settings = switches::rows(switches, &choice.allowed);
        if offers_service {
            settings[ALLOWED.len() - 1].needs = Some(ALLOWED.len());
            settings.push(Row {
                label: AT_LOGIN.into(),
                on: choice.at_login,
                ..Row::default()
            });
        }
        let title = match devices {
            1 => "Which Android should the fleet get?".to_owned(),
            many => format!("Which Android should the fleet get? Up to {many} of them."),
        };
        let menu = Menu::new(title, rows, "What else is allowed?".into(), settings);
        let menu = (self.person.choose(menu.at_most(devices))).map_err(failed)?;
        Ok(menu.map(|menu| Choice {
            android: (self.images.iter().zip(&menu.rows))
                .filter(|(_, row)| row.on)
                .map(|(image, _)| image.package())
                .collect(),
            allowed: switches::chosen(switches, &menu.settings),
            at_login: menu.settings.get(ALLOWED.len()).is_some_and(|row| row.on),
        }))
    }

    /// Asks before devices in use are taken back. True when none is.
    fn may_interrupt(&self) -> Result<bool, Failure> {
        let held = held(&self.workers());
        if held == 0 {
            return Ok(true);
        }
        let question = format!(
            "{held} device(s) are in use. They get up to 10 minutes to finish, and this command waits for them. Go on? [y/N] "
        );
        Ok(self.person.confirm(&question) == Some(true))
    }

    /// Keeps what was chosen, with the token of the link when there is one.
    fn enroll(
        &self,
        link: Option<&Link>,
        record: Option<Record>,
        choice: Choice,
    ) -> Result<Record, Failure> {
        let restart_pending = choice.at_login && self.is_served();
        let Some(link) = link else {
            let before = record.ok_or_else(|| failed("This machine has not joined a fleet."))?;
            let record = Record {
                choice,
                restart_pending,
                ..before
            };
            record.save(&self.folder).map_err(failed)?;
            return Ok(record);
        };
        // The link works once: whatever could fail on this machine is found before it is used.
        let new = record.is_none();
        let mut record = record.unwrap_or_else(|| Record::new(link.origin.clone()));
        record.choice = choice;
        record.restart_pending = restart_pending;
        let slot = record.devices.len() + 1;
        use std::os::unix::fs::OpenOptionsExt;
        store::ensure_dir(&self.folder.tokens()).map_err(failed)?;
        // An interrupted enrollment can leave a token before its record. Never
        // overwrite it or exchange another single-use link for the same slot.
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.folder.token(slot))
            .and_then(|file| file.sync_all())
            .map_err(|_| failed("Cannot reserve the next token. Inspect the joined tokens before trying again. The link was not used."))?;
        let joined = (self.exchange)(link).map_err(|problem| {
            let _ = files::remove(&self.folder.token(slot));
            if new {
                // Only empty folders go.
                let _ = std::fs::remove_dir(self.folder.tokens());
                let _ = std::fs::remove_dir(&self.folder.0);
            }
            failed(problem)
        })?;
        files::write_private(&self.folder.token(slot), &joined.token).map_err(failed)?;
        record.devices.push(Device {
            id: joined.id,
            name: joined.name,
        });
        record.save(&self.folder).map_err(failed)?;
        Ok(record)
    }

    /// Writes the workers file and starts the service. `adds` is whether a device was added, for
    /// which the machine has to be right. None when the workers are to run in this
    /// terminal; else what is still for the person to do.
    fn start(
        &self,
        record: &Record,
        adds: bool,
        json: bool,
    ) -> Result<Option<Vec<String>>, String> {
        let say = |text: &str| {
            if !json {
                eprintln!("{text}");
            }
        };
        let path = self.folder.workers();
        let before = files::read_own(&path, crate::workers::config::MAX_FILE)?;
        let prepared = self.prepare(record, adds);
        let result = match prepared {
            Ok(warnings) => {
                for warning in warnings {
                    say(&format!("Note: {warning}"));
                }
                if record.choice.at_login {
                    say("Starting…");
                    self.service.install(&path).map(Some)
                } else if self.service.installed().is_some() {
                    say("Stopping the service…");
                    self.service.remove().map(|()| None)
                } else {
                    Ok(None)
                }
            }
            Err(problem) => Err(problem),
        };
        if result.is_err()
            && let Some(before) = before
        {
            files::write_private(&path, &before)?;
        }
        result
    }

    /// Keep the order the person chose. Only create recipes after confirmation.
    fn configuration(&self, record: &Record, create: bool) -> Result<Value, String> {
        let mut pins = Vec::new();
        for package in &record.choice.android {
            let image = (self.images.iter())
                .find(|image| image.package() == *package)
                .ok_or_else(|| format!("{package} is not installed."))?;
            pins.push(recipe(&self.folder.pool(), image, create)?.pin());
        }
        Ok(workers_file(record, &pins, &self.folder))
    }

    /// Makes the pool, the recipes and the workers file, and checks them. Answers with warnings.
    fn prepare(&self, record: &Record, adds: bool) -> Result<Vec<String>, String> {
        files::private_folder(&self.folder.pool())?;
        // A pool takes recipes once it has slots.
        for slot in 1..=record.devices.len() {
            files::private_folder(&self.folder.pool().join(slot.to_string()))?;
        }
        let text = serde_json::to_string_pretty(&self.configuration(record, true)?)
            .map_err(|error| error.to_string())?;
        files::write_private(&self.folder.workers(), &text)?;
        let mut warnings = Vec::new();
        for verb in ["setup", "check"] {
            let (ok, said) = self.work(verb)?;
            if !ok {
                // The file is this command's own, so what `check` finds is the machine's.
                if adds || verb == "setup" {
                    return Err(sentences(&said));
                }
                warnings.push(sentences(&said));
            }
            warnings.extend(texts(&said["warnings"]));
        }
        Ok(warnings)
    }

    /// Waits until a device can be borrowed, as the first start takes a while.
    fn wait_for_a_device(&self) {
        eprintln!("Starting Android for the first time. This can take a minute or two…");
        let mut waited = 0;
        while waited < READY_WITHIN && usable(&self.workers()) == 0 {
            (self.pause)(Duration::from_secs(POLL.into()));
            waited += POLL;
        }
    }

    fn say(&self, record: &Record, notes: &[String], json: bool, workers: &Value) {
        if json {
            let mut told = self.told(record, workers);
            told["notes"] = json!(notes);
            print_json(&told);
            return;
        }
        println!(
            "This machine has joined {} as {}.",
            record.hub,
            record.names()
        );
        println!("{}", self.offered(record));
        println!("{}", now(workers));
        if !notes.is_empty() {
            println!("\nStill yours to do:");
            for note in notes {
                println!("  - {note}");
            }
        }
        println!(
            "\nChange that with tether-fleet join, look with tether-fleet join status, end it with tether-fleet join leave. Another link lends one more device at the same time."
        );
    }

    fn told(&self, record: &Record, workers: &Value) -> Value {
        json!({
            // Its place in the fleet, which it has from the link on. `ready` is what it lends now.
            "joined": true,
            "hub": record.hub,
            "hosts": record.devices,
            "android": record.choice.android,
            "allowed": record.choice.allowed,
            "atLogin": record.choice.at_login,
            "running": workers["running"] == true,
            "ready": usable(workers) - held(workers),
            "inUse": held(workers),
            "workersFile": self.folder.workers(),
        })
    }

    /// What the machine lends and allows, in two lines.
    fn offered(&self, record: &Record) -> String {
        let choice = &record.choice;
        let names: Vec<String> = (choice.android.iter())
            .map(|package| {
                (self.images.iter().find(|image| image.package() == *package)).map_or_else(
                    || format!("{package} (not installed)"),
                    |image| format!("{} (API {})", android(image.api), level(image)),
                )
            })
            .collect();
        format!(
            "It lends {} at a time with {}.\nAllowed: {}.",
            emulators(record.devices.len()),
            names.join(", "),
            if choice.allowed.is_empty() {
                "nothing more".to_owned()
            } else {
                choice.allowed.join(", ")
            }
        )
    }

    fn status(&self, json: bool) -> Result<i32, Failure> {
        let Some(record) = self.joined(json, "joined")? else {
            return Ok(exit::OK);
        };
        let workers = self.workers();
        if json {
            print_json(&self.told(&record, &workers));
        } else {
            println!(
                "This machine is {} in the fleet at {}.",
                record.names(),
                record.hub
            );
            println!("{}", self.offered(&record));
            println!("{}", now(&workers));
            println!(
                "More: tether-fleet worker status {}",
                tether_service::ops::quoted(&self.folder.workers().to_string_lossy())
            );
        }
        Ok(if workers["running"] == true && usable(&workers) > 0 {
            exit::OK
        } else {
            exit::FAILED
        })
    }

    /// The record, or a word that there is none.
    fn joined(&self, json: bool, field: &str) -> Result<Option<Record>, Failure> {
        let record = Record::load(&self.folder).map_err(failed)?;
        if record.is_none() {
            if json {
                print_json(&json!({field: false}));
            } else {
                println!("This machine has not joined a fleet with tether-fleet join.");
            }
        }
        Ok(record)
    }

    fn service_stopped(&self) -> Result<(), String> {
        if self.service.installed().is_some() {
            return Err("The workers service is still installed. Stop it before leaving.".into());
        }
        Ok(())
    }

    fn leave(
        &self,
        yes: bool,
        json: bool,
        pending: Option<cleanup::Pending>,
    ) -> Result<i32, Failure> {
        let (record, ready) = if let Some(pending) = &pending {
            self.service_stopped().map_err(failed)?;
            (pending.record().clone(), None)
        } else {
            let Some(record) = self.joined(json, "left")? else {
                return Ok(exit::OK);
            };
            let checked = self.folder.for_leave(&record).map_err(failed)?;
            self.check_alone()?;
            (record, Some(checked))
        };
        if !yes {
            if json || !self.person.here() {
                return Err(usage(
                    "Nothing was changed: nobody is at a terminal to say yes. Run it again with --yes.",
                ));
            }
            let question = format!(
                "This machine leaves the fleet at {}. A device in use gets up to 10 minutes to finish, and this command waits for it. The Android SDK stays.\nLeave? [y/N] ",
                record.hub
            );
            if self.person.confirm(&question) != Some(true) {
                println!("Nothing was changed.");
                return Ok(exit::OK);
            }
        }
        if !json {
            eprintln!("Stopping…");
        }
        if let Some((file, original)) = ready {
            self.empty_and_leave(&record, &file, &original)?;
        } else if let Some(pending) = pending {
            pending
                .finish(&self.folder, true, || self.service_stopped())
                .map_err(failed)?;
        }
        if json {
            print_json(&json!({"left": true, "hub": record.hub, "hosts": record.devices}));
        } else {
            let remove: Vec<String> = (record.devices.iter())
                .map(|device| format!("tether hub host remove {}", device.id))
                .collect();
            println!(
                "This machine has left the fleet. The hub still lists {} as not connected until an administrator removes it: Settings ▸ Hub on the fleet page, or on the hub's computer {}.",
                record.names(),
                remove.join(" and ")
            );
        }
        Ok(exit::OK)
    }

    fn empty_and_leave(
        &self,
        record: &Record,
        file: &crate::workers::config::WorkersFile,
        original: &record::Layout,
    ) -> Result<(), Failure> {
        let unchanged = || {
            let (_, current) = self.folder.for_leave(record).map_err(failed)?;
            if &current != original {
                return Err(failed(
                    "The joined files changed. Inspect them before leaving.",
                ));
            }
            cleanup::check_events(&self.folder).map_err(failed)
        };
        unchanged()?;
        self.check_alone()?;
        if self.service.installed().is_some() {
            self.service.remove().map_err(failed)?;
        }
        let stopped = || {
            unchanged()?;
            self.service_stopped().map_err(failed)
        };
        stopped()?;
        let joined = Leaving::take(file).map_err(failed)?;
        stopped()?;
        let said = (self.empty)(&joined).map_err(failed)?;
        if said["clean"] != true || said["applied"] != true {
            return Err(failed(format!(
                "Some devices could not be deleted, so their files stay: {}",
                sentences(&said)
            )));
        }
        stopped()?;
        let _locks = crate::workers::recover::lock_empty_pool(&joined).map_err(failed)?;
        stopped()?;
        cleanup::Pending::commit(&self.folder, record, original)
            .and_then(|pending| pending.finish(&self.folder, false, || self.service_stopped()))
            .map_err(failed)
    }
}

fn no_image() -> String {
    format!(
        "No system image of a whole API level is installed. Install one with sdkmanager, such as system-images;android-36;google_apis;{}.",
        crate::android::abi().unwrap_or("x86_64")
    )
}

fn emulators(count: usize) -> String {
    match count {
        1 => "one Android emulator".into(),
        many => format!("{many} Android emulators"),
    }
}

/// The API level of an image as its package names it, such as 35.
fn level(image: &SystemImage) -> &str {
    (image.platform.strip_prefix("android-")).unwrap_or(&image.platform)
}

/// What people call an API level.
fn android(api: u32) -> String {
    match api {
        29..=31 => format!("Android {}", api - 19),
        32 => "Android 12L".into(),
        33.. => format!("Android {}", api - 20),
        _ => format!("Android with API {api}"),
    }
}

fn kind(image: &SystemImage) -> &str {
    match image.tag.as_str() {
        "google_apis" => "Google APIs",
        "google_apis_playstore" => "Google Play",
        "default" => "without Google's services",
        other => image.tag_display.as_deref().unwrap_or(other),
    }
}

/// The recipe that starts a phone from `image`, made only when requested and absent.
fn recipe(pool: &Path, image: &SystemImage, create: bool) -> Result<Baseline, String> {
    let id = format!(
        "{}@1",
        auto::slug(&format!("{}-{}", image.platform, image.tag))
    );
    let spec = format!("phone@{}", image.relative_folder());
    let made = match Baseline::load(pool, &id) {
        Err(MISSING) if create => Baseline::create(pool, &id, Platform::Android, &spec)?,
        found => found?,
    };
    if made.platform() != Platform::Android || made.spec() != spec || made.image().is_some() {
        return Err(format!(
            "The recipe {id} in {} starts another image.",
            pool.display()
        ));
    }
    Ok(made)
}

fn permissions(choice: &Choice) -> (Vec<&'static str>, Vec<Feature>, bool) {
    let mut approve = Vec::new();
    let mut offer = Vec::new();
    let mut updates = false;
    for given in switches::given(&ALLOWED, &choice.allowed) {
        match given {
            Gives::Tool(name) => approve.push(*name),
            Gives::Offer(feature) => offer.push(*feature),
            Gives::Updates => updates = true,
        }
    }
    (approve, offer, updates)
}

/// The file `tether-fleet worker` reads. Every device is kept started; with several versions of
/// Android the first ones get the devices that are left over.
fn workers_file(record: &Record, pins: &[String], folder: &Folder) -> Value {
    let total = record.devices.len();
    let (approve, offer, hub_updates) = permissions(&record.choice);
    let targets: Vec<Value> = (pins.iter().enumerate())
        .map(|(at, pin)| {
            let count = total / pins.len() + usize::from(at < total % pins.len());
            json!({"baseline": pin, "ready": count, "started": count})
        })
        .collect();
    json!({
        "version": 1,
        "hub": record.hub,
        "hub_updates": hub_updates,
        "pool": folder.pool(),
        "state": folder.state(),
        "tokens": folder.tokens(),
        "limits": {
            "total": total,
            "ios": 0,
            "android": total,
            "reserve_gb": RESERVE_GB,
            "android_gb": ANDROID_GB,
            "free_disk_gb": FREE_DISK_GB,
            "approve": approve,
            "offer": offer,
        },
        "targets": targets,
    })
}

fn slots(workers: &Value) -> impl Iterator<Item = &Value> {
    workers["slots"].as_array().into_iter().flatten()
}

fn held(workers: &Value) -> usize {
    (slots(workers).filter(|slot| slot["state"] == "held")).count()
}

/// The devices a booking can have, and those that are in use.
fn usable(workers: &Value) -> usize {
    slots(workers)
        .filter(|slot| slot["bookable"] == true || slot["state"] == "held")
        .count()
}

/// How the workers are, in a sentence.
fn now(workers: &Value) -> String {
    if workers["running"] != true {
        return "It does not run. tether-fleet join starts it.".into();
    }
    let (held, usable) = (held(workers), usable(workers));
    if usable > 0 {
        return format!("Now: {} ready, {held} in use.", usable - held);
    }
    let why = match workers["fill"]["waiting_for"].as_str() {
        Some("limit_memory" | "memory_pressure") => {
            "It is short of memory now and starts a device once some is free."
        }
        Some("low_disk") => "Its disk is nearly full, so no device starts until there is space.",
        Some("target_stopped") => {
            "Android failed to start three times in a row. tether-fleet service logs workers shows why."
        }
        _ => "No device is ready yet. tether-fleet join status shows when one is.",
    };
    why.into()
}

fn texts(value: &Value) -> Vec<String> {
    (value.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// What a command of `tether-fleet worker` found wrong, from its JSON.
fn sentences(said: &Value) -> String {
    let lines = [texts(&said["problems"]), texts(&said["report"])].concat();
    if lines.is_empty() {
        "tether-fleet worker did not say why.".into()
    } else {
        lines.join(" ")
    }
}
