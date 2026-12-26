//! `tether join`: puts this Mac's own simulators and emulators in a fleet. It takes the link an
//! administrator got from Add Mac, asks which devices to offer, keeps the token and runs
//! `tether serve` with the options that fit, as a service or in this terminal. Run again, it
//! changes the same Mac instead of adding another (docs/fleet-macs.md).
//!
//! `tether lend` is for devices that are made for each borrower; this is for the ones the Mac has.

pub(crate) mod allowed;
mod devices;
mod menu;
mod record;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use tether_fleet_client::http_client::HttpClient;
use tether_hub_link::mac_join::{self, Link};
use tether_service::command::{self as service, Prepared, Problem, Situation};
use tether_service::manager::Live;
use tether_service::ops::{self, Context, State};
use tether_service::{Home, Identity, Kind, Platform, Service, files, suffix_for};

use crate::render::print_json;
use crate::session::{Failure, exit};
use crate::terminal;
use devices::Found;
use menu::{Menu, Row};
use record::{Choice, Folder, Record};

/// The most devices `--offer` takes.
const MOST: usize = 64;
const AT_LOGIN: &str = "Start by itself when I log in";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verb {
    #[default]
    Join,
    Status,
    Leave,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    /// The link from Add Mac.
    pub link: Option<String>,
    /// `--devices`: names or ids, or all.
    pub devices: Option<String>,
    /// `--allow`: what else the fleet may do, instead of what was allowed before.
    pub allow: Option<String>,
    pub foreground: bool,
    pub yes: bool,
}

impl Request {
    /// Refuses words and options that do not go together.
    pub fn checked(self) -> Result<Self, String> {
        let only_verb = Self {
            verb: self.verb,
            yes: self.yes && self.verb == Verb::Leave,
            ..Self::default()
        };
        if self.verb != Verb::Join && self != only_verb {
            return Err(match self.verb {
                Verb::Leave => "join leave takes --yes and --json only",
                _ => "join status takes --json only",
            }
            .into());
        }
        if let Some(words) = &self.allow {
            allowed::parse(words)?;
        }
        if self
            .link
            .as_deref()
            .is_some_and(|link| Link::parse(link).is_none())
        {
            return Err("this is not a link that adds a Mac. Add Mac on the fleet page, or tether hub host add on the hub's computer, shows the whole command".into());
        }
        Ok(self)
    }

    /// `choice` with what the options say.
    fn over(&self, choice: &Choice, found: &Found) -> Result<Choice, String> {
        Ok(Choice {
            devices: match self.devices.as_deref().map(str::trim) {
                None => choice.devices.clone(),
                Some("all") => Vec::new(),
                Some(names) => devices::named(&found.devices, names)?,
            },
            allowed: match &self.allow {
                None => choice.allowed.clone(),
                Some(words) => allowed::parse(words)?,
            },
            at_login: choice.at_login && !self.foreground,
        })
    }
}

pub fn run(request: &Request, json: bool) -> i32 {
    match live(request, json) {
        Ok(status) => status,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            failure.code
        }
    }
}

fn failed(message: impl Into<String>) -> Failure {
    Failure::new(exit::FAILED, message)
}

fn usage(message: impl Into<String>) -> Failure {
    Failure::new(exit::USAGE, message)
}

type Variable<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Checks the options of a service before anything is written.
type Prepare<'a> = &'a dyn Fn(Kind, &[String], &Situation) -> Result<Prepared<'static>, Problem>;

/// This Mac, or a test's stand-in for it.
struct World<'a> {
    folder: Folder,
    context: Context<'a>,
    prepare: Prepare<'a>,
    /// The names of the environment's variables, and their values.
    names: Vec<String>,
    variable: Variable<'a>,
    find: &'a dyn Fn() -> Found,
    /// Exchanges a link for the Mac's id, name and token.
    exchange: &'a dyn Fn(&Link) -> Result<Joined, String>,
    /// Whether a service that runs has joined its hub.
    has_joined: &'a dyn Fn(&Context, &Service, &str) -> bool,
    person: &'a dyn Person,
    /// Runs `tether serve` with these options here. It returns only when that failed.
    serve: &'a dyn Fn(&[String]) -> Failure,
    /// Whether Simulator shares the Mac's clipboard with its devices.
    syncs_pasteboard: bool,
}

/// Whoever is at the terminal.
trait Person {
    fn here(&self) -> bool;
    /// The link, typed or pasted.
    fn link(&self) -> Option<String>;
    /// The menu as it was answered; None when they cancelled.
    fn choose(&self, menu: Menu) -> Result<Option<Menu>, String>;
    fn confirm(&self, text: &str, question: &str) -> Option<bool>;
}

struct AtTerminal;

impl Person for AtTerminal {
    fn here(&self) -> bool {
        menu::available()
    }

    fn link(&self) -> Option<String> {
        terminal::line(
            "To add this Mac, an administrator opens Settings ▸ Hub on the fleet page and chooses Add Mac.\nPaste the link or the command shown there: ",
        )
    }

    fn choose(&self, menu: Menu) -> Result<Option<Menu>, String> {
        menu::ask(menu)
    }

    fn confirm(&self, text: &str, question: &str) -> Option<bool> {
        terminal::confirm(text, question)
    }
}

/// What the hub answers a link with.
struct Joined {
    id: String,
    name: String,
    token: String,
}

/// Runs the request on this Mac.
fn live(request: &Request, json: bool) -> Result<i32, Failure> {
    if !cfg!(target_os = "macos") {
        return Err(failed(
            "tether join works on a Mac. A Linux machine or a Windows PC joins a fleet with tether-fleet worker (docs/fleet-disposable-workers.md).",
        ));
    }
    let variable = |name: &str| std::env::var(name).ok();
    tether_service::refuse_root(variable, "tether join").map_err(failed)?;
    let home = Home::from_environment(variable)
        .ok_or_else(|| failed("HOME is not set to an absolute folder."))?;
    let prepare = |kind: Kind, options: &[String], situation: &Situation| {
        crate::service::prepare(kind, options, situation, &|name: &str| {
            situation.variable(name, &variable)
        })
    };
    let world = World {
        folder: Folder::of(&home),
        context: Context {
            platform: Platform::current(),
            identity: (crate::service::service_identity())
                .unwrap_or_else(|| Identity::from_environment(variable)),
            system: &Live,
            user: tether_service::user_name(variable),
            command: "tether service".into(),
            home,
        },
        prepare: &prepare,
        names: std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        variable: &variable,
        find: &devices::find,
        exchange: &exchange,
        has_joined: &|context, service, hub| {
            ops::has_reached(context, service, &crate::service::joined(hub))
        },
        person: &AtTerminal,
        serve: &serve,
        syncs_pasteboard: crate::lend::syncs_pasteboard(),
    };
    match request.verb {
        Verb::Join => world.join(request, json),
        Verb::Status => world.status(json),
        Verb::Leave => world.leave(request.yes, json),
    }
}

/// Whether a variable of this shell may reach the Mac that `tether join` runs. A setting of
/// `tether serve` is no choice somebody made here, and could allow what they left off.
fn reaches_the_mac(name: &str) -> bool {
    !name.starts_with("TETHER_SERVE_") && !matches!(name, "TETHER_HUB_TOKEN" | "TETHER_MCP_SOCKET")
}

/// `tether serve` with `options`, without those of `names` that may not reach it.
fn serve_command(
    program: &Path,
    options: &[String],
    names: impl Iterator<Item = OsString>,
) -> Command {
    let mut command = Command::new(program);
    command.arg("serve").args(options);
    for name in names.filter(|name| !reaches_the_mac(&name.to_string_lossy())) {
        command.env_remove(name);
    }
    command
}

/// Becomes `tether serve`, which has this terminal from then on.
fn serve(options: &[String]) -> Failure {
    use std::os::unix::process::CommandExt;
    let program = match tether_service::workers::this_program() {
        Ok(program) => program,
        Err(problem) => return failed(problem),
    };
    let names = std::env::vars_os().map(|(name, _)| name);
    let error = serve_command(&program, options, names).exec();
    failed(format!("Could not start tether serve: {error}"))
}

/// Asks the hub for the token the link stands for.
fn exchange(link: &Link) -> Result<Joined, String> {
    let client = HttpClient::hub_without_token(&link.origin, "The link")?;
    let body = json!({"secret": link.secret}).to_string();
    let answer = client
        .administer(
            tether_hub_link::administration::Verb::Post,
            mac_join::PATH,
            Some(body),
        )
        .map_err(|problem| {
            let problem = problem.to_string();
            format!(
                "Could not use the link: {}. If it is refused the next time, ask for a new one.",
                problem.trim_end_matches('.')
            )
        })?;
    joined(answer.status, &answer.answer, &link.origin)
}

/// Reads the hub's answer to a link.
fn joined(status: u16, answer: &Value, origin: &str) -> Result<Joined, String> {
    if status == 404 {
        return Err(format!(
            "The hub at {origin} knows no such links. Update it, or join with a token: tether serve --hub {origin} --hub-token-file <file>."
        ));
    }
    if status != 200 {
        // The hub's own words, as one plain line.
        let said = answer["error"].as_str().unwrap_or_default();
        let said: String = said.chars().filter(|c| !c.is_control()).take(300).collect();
        return Err(if said.is_empty() {
            format!("The hub refused the link with status {status}.")
        } else {
            said
        });
    }
    let text = |value: &Value, longest: usize| {
        (value.as_str())
            .filter(|text| {
                !text.is_empty() && text.len() <= longest && !text.chars().any(char::is_control)
            })
            .map(str::to_owned)
    };
    (|| {
        Some(Joined {
            id: text(&answer["host"]["id"], 100)?,
            name: text(&answer["host"]["name"], 200)?,
            token: text(&answer["token"], 200)?,
        })
    })()
    .ok_or_else(|| "The hub's answer to the link was not understood. Update tether.".to_owned())
}

impl World<'_> {
    fn service(&self) -> Service {
        let default = self.context.home.default_mac_state();
        Service::new(Kind::Mac, suffix_for(&self.folder.state(), Some(&default)))
    }

    fn state(&self) -> State {
        ops::entry(&self.context, &self.service()).state
    }

    /// Whether this Mac's service is joined to its hub now.
    fn is_joined(&self, hub: &str) -> bool {
        (self.has_joined)(&self.context, &self.service(), hub)
    }

    /// Whether `tether join --foreground` runs in some terminal.
    fn runs_in_a_terminal(&self) -> bool {
        self.state() != State::Running && UnixStream::connect(self.folder.socket()).is_ok()
    }

    /// Runs `tether service <words>`. What it prints is kept for the failure.
    fn run_service(&self, words: &[String]) -> Result<(), String> {
        let request = service::parse(words, None)?;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let variable = |name: &str| {
            (reaches_the_mac(name))
                .then(|| (self.variable)(name))
                .flatten()
        };
        let names: Vec<String> = (self.names.iter())
            .filter(|name| reaches_the_mac(name))
            .cloned()
            .collect();
        let status = service::run_in(
            &self.context,
            &request,
            &self.prepare,
            &names,
            &variable,
            &mut out,
            &mut err,
        );
        if status == service::exit::OK {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&err).trim().to_owned();
        Err(if said.is_empty() {
            "This Mac's service did not come up.".to_owned()
        } else {
            said
        })
    }

    fn remove_service(&self) -> Result<(), String> {
        if self.state() == State::NotInstalled {
            return Ok(());
        }
        let folder = self.folder.state();
        let words = ["remove", "mac", "--state-dir", files::text(&folder)?];
        self.run_service(&words.map(str::to_owned))
    }

    /// The link to use: the one given, the one asked for, or none when this Mac has joined.
    fn link(&self, request: &Request, record: Option<&Record>) -> Result<Option<Link>, Failure> {
        const NEEDED: &str = "This Mac has not joined a fleet yet. An administrator opens Settings ▸ Hub on the fleet page and chooses Add Mac, or runs tether hub host add <name> on the hub's computer. Run the command shown there.";
        let given = match (&request.link, record) {
            (Some(link), _) => Some(link.clone()),
            (None, Some(_)) => return Ok(None),
            (None, None) if self.person.here() => self.person.link(),
            (None, None) => None,
        };
        let Some(given) = given.filter(|given| !given.trim().is_empty()) else {
            return Err(usage(NEEDED));
        };
        let given = given.trim();
        // People copy the whole command.
        let given = given.strip_prefix("tether join ").unwrap_or(given);
        let link = Link::parse(given).ok_or_else(|| {
            usage("This is not a link that adds a Mac. Copy the whole command that Add Mac shows.")
        })?;
        let Some(record) = record else {
            return Ok(Some(link));
        };
        if record.hub != link.origin {
            return Err(failed(format!(
                "This Mac has joined the fleet at {} as “{}”. Leave it first with tether join leave, then use the link.",
                record.hub, record.name
            )));
        }
        if self.is_joined(&record.hub) {
            eprintln!(
                "This Mac is in this fleet already, as “{}”. The link was not used.",
                record.name
            );
            return Ok(None);
        }
        Ok(Some(link))
    }

    fn join(&self, request: &Request, json: bool) -> Result<i32, Failure> {
        let record = Record::load(&self.folder).map_err(failed)?;
        let asks = !request.yes;
        if asks && (json || !self.person.here()) {
            return Err(usage(
                "Nothing was changed: without a terminal, or with --json, there is no list to choose from. Run it again with --yes, and --devices <names> or --devices all.",
            ));
        }
        if !asks && record.is_none() && request.devices.is_none() {
            return Err(usage(
                "Say which devices to offer: --devices <names>, or --devices all.",
            ));
        }
        if self.runs_in_a_terminal() {
            return Err(failed(
                "tether join runs in a terminal on this Mac. Stop it there with Control-C first.",
            ));
        }
        let link = self.link(request, record.as_ref())?;
        let found = (self.find)();
        let before = record.as_ref().map_or_else(
            || Choice {
                at_login: true,
                ..Choice::default()
            },
            |record| record.choice.clone(),
        );
        let mut choice = request.over(&before, &found).map_err(usage)?;
        if asks {
            // Nothing is ticked for a Mac that never joined and was given no names.
            let ticks_all =
                choice.devices.is_empty() && (record.is_some() || request.devices.is_some());
            let hub = (link.as_ref().map(|link| &link.origin))
                .or(record.as_ref().map(|record| &record.hub))
                .map_or("", String::as_str);
            let Some(chosen) = self.ask(hub, &found, &choice, ticks_all)? else {
                println!("Nothing was changed.");
                return Ok(exit::OK);
            };
            choice = chosen;
        }
        if choice.devices.len() > MOST {
            return Err(usage(format!(
                "Choose at most {MOST} devices, or offer every one with --devices all."
            )));
        }
        let running = record.as_ref().map(|record| record.choice.clone());
        // Starting it anew would interrupt whoever uses a device.
        if let Some(record) = &record
            && link.is_none()
            && running.as_ref() == Some(&choice)
            && choice.at_login
            && self.state() == State::Running
            && self.is_joined(&record.hub)
        {
            self.say(record, &found, json);
            return Ok(exit::OK);
        }
        let record = self.enroll(link.as_ref(), record, choice)?;
        let options = record.options(&self.folder).map_err(failed)?;
        if !record.choice.at_login {
            self.remove_service().map_err(failed)?;
            eprintln!(
                "Joining {} as “{}”. Control-C ends it; tether join starts it again.",
                record.hub, record.name
            );
            return Err((self.serve)(&options));
        }
        if !json {
            eprintln!("Starting. This takes a few seconds…");
        }
        let mut words = vec!["install".to_owned(), "mac".to_owned()];
        words.extend(options);
        self.run_service(&words).map_err(|said| {
            // The service from before runs again, so `status` has to tell what that one allows.
            if let Some(choice) = running
                && let Err(problem) = (Record { choice, ..record.clone() }).save(&self.folder)
            {
                eprintln!("{problem}");
            }
            failed(format!(
                "{said}\nThis Mac keeps its token. Once that is solved, run tether join again without the link."
            ))
        })?;
        self.say(&record, &found, json);
        Ok(exit::OK)
    }

    /// Shows the list and reads it back.
    fn ask(
        &self,
        hub: &str,
        found: &Found,
        choice: &Choice,
        ticks_all: bool,
    ) -> Result<Option<Choice>, Failure> {
        let mut ids: Vec<String> = (found.devices.iter())
            .map(|device| device.id.clone())
            .collect();
        let mut rows: Vec<Row> = (found.devices.iter())
            .map(|device| Row {
                label: device.name.clone(),
                detail: device.system.clone(),
                on: ticks_all || is_among(&choice.devices, &device.id),
                needs: None,
            })
            .collect();
        for gone in choice.devices.iter().filter(|id| !is_among(&ids, id)) {
            rows.push(Row {
                label: gone.clone(),
                detail: "not on this Mac now".into(),
                on: true,
                needs: None,
            });
        }
        let missing = rows.len() - ids.len();
        ids.extend(
            rows[rows.len() - missing..]
                .iter()
                .map(|row| row.label.clone()),
        );
        for note in &found.notes {
            eprintln!("Note: {note}");
        }
        if rows.is_empty() {
            return Err(failed(
                "This Mac has no simulator and no emulator to offer. Add one in Xcode or Android Studio, then run tether join again.",
            ));
        }
        eprintln!(
            "Everyone in the fleet at {hub} can use the devices you choose, without asking you. Real devices are never offered."
        );
        if self.syncs_pasteboard {
            eprintln!(
                "Note: Simulator's Edit ▸ Automatically Sync Pasteboard is on, so they can also paste what you copy on this Mac. Turn it off there first."
            );
        }
        let mut settings: Vec<Row> = (allowed::ALL.iter())
            .map(|allowed| Row {
                label: allowed.label.into(),
                detail: allowed.detail.into(),
                on: choice.allowed.iter().any(|word| word == allowed.word),
                needs: allowed.needs_agents.then_some(0),
            })
            .collect();
        settings.push(Row {
            label: AT_LOGIN.into(),
            on: choice.at_login,
            ..Row::default()
        });
        let title = "Which devices should the fleet get?".to_owned();
        let menu = self
            .person
            .choose(Menu::new(
                title,
                rows,
                "What else is allowed?".into(),
                settings,
            ))
            .map_err(failed)?;
        Ok(menu.map(|menu| Choice {
            // Every device, later ones included, stays that until one is taken out.
            devices: if ticks_all && menu.rows.iter().all(|row| row.on) {
                Vec::new()
            } else {
                (menu.rows.iter().zip(ids))
                    .filter(|(row, _)| row.on)
                    .map(|(_, id)| id)
                    .collect()
            },
            allowed: (allowed::ALL.iter().zip(&menu.settings))
                .filter(|(_, row)| row.on)
                .map(|(allowed, _)| allowed.word.to_owned())
                .collect(),
            at_login: menu.settings[allowed::ALL.len()].on,
        }))
    }

    /// Keeps what was chosen, with the token of the link when there is one.
    fn enroll(
        &self,
        link: Option<&Link>,
        record: Option<Record>,
        choice: Choice,
    ) -> Result<Record, Failure> {
        // The link works once: whatever could fail on this Mac is found before it is used.
        files::private_folder(&self.folder.0).map_err(failed)?;
        let record = match (link, record) {
            (Some(link), before) => {
                let trial = self.folder.0.join("trial");
                files::write_private(&trial, "").map_err(failed)?;
                files::remove(&trial).map_err(failed)?;
                let joined = (self.exchange)(link).map_err(|problem| {
                    if before.is_none() {
                        // Only an empty folder goes.
                        let _ = std::fs::remove_dir(&self.folder.0);
                    }
                    failed(problem)
                })?;
                files::write_private(&self.folder.token(), &joined.token).map_err(failed)?;
                if let Some(before) = before {
                    eprintln!(
                        "This Mac was “{}” in this fleet before. An administrator can remove that entry.",
                        before.name
                    );
                }
                Record::new(link.origin.clone(), joined.id, joined.name, choice)
            }
            (None, Some(before)) => Record { choice, ..before },
            (None, None) => return Err(failed("This Mac has not joined a fleet.")),
        };
        record.save(&self.folder).map_err(failed)?;
        Ok(record)
    }

    fn say(&self, record: &Record, found: &Found, json: bool) {
        if json {
            print_json(&self.told(record));
            return;
        }
        let joined = self.is_joined(&record.hub);
        println!(
            "{} {} as “{}”.",
            if joined {
                "This Mac has joined"
            } else {
                "This Mac runs, and joins when the hub answers:"
            },
            record.hub,
            record.name
        );
        println!("{}", offered(&record.choice, found));
        println!(
            "\nChange that with tether join, look with tether join status, end it with tether join leave."
        );
    }

    fn told(&self, record: &Record) -> Value {
        let choice = &record.choice;
        let devices: Value = if choice.devices.is_empty() {
            "all".into()
        } else {
            json!(choice.devices)
        };
        let state = self.state();
        json!({
            "joined": state == State::Running && self.is_joined(&record.hub),
            "hub": record.hub,
            "host": {"id": record.id, "name": record.name},
            "devices": devices,
            "allowed": choice.allowed,
            "atLogin": choice.at_login,
            "service": state.word(),
        })
    }

    fn status(&self, json: bool) -> Result<i32, Failure> {
        let Some(record) = Record::load(&self.folder).map_err(failed)? else {
            if json {
                print_json(&json!({"joined": false}));
            } else {
                println!("This Mac has not joined a fleet with tether join.");
            }
            return Ok(exit::OK);
        };
        let told = self.told(&record);
        let joined = told["joined"] == true;
        let terminal = self.runs_in_a_terminal();
        if json {
            let mut told = told;
            told["terminal"] = terminal.into();
            print_json(&told);
        } else {
            let folder = files::text(&self.folder.state())
                .map_err(failed)?
                .to_owned();
            let folder = crate::app::shell_word(&folder);
            println!(
                "This Mac is “{}” in the fleet at {}.",
                record.name, record.hub
            );
            println!("{}", offered(&record.choice, &(self.find)()));
            println!(
                "{}",
                match self.state() {
                    State::Running if joined => "It is joined now.".to_owned(),
                    State::Running => format!(
                        "It runs and is not joined now. tether service logs mac --state-dir {folder} shows why."
                    ),
                    _ if terminal =>
                        "It runs in a terminal, which says whether it is joined.".into(),
                    _ => "It does not run. tether join starts it.".into(),
                }
            );
        }
        Ok(if joined || terminal {
            exit::OK
        } else {
            exit::FAILED
        })
    }

    fn leave(&self, yes: bool, json: bool) -> Result<i32, Failure> {
        let Some(record) = Record::load(&self.folder).map_err(failed)? else {
            if json {
                print_json(&json!({"left": false}));
            } else {
                println!("This Mac has not joined a fleet with tether join.");
            }
            return Ok(exit::OK);
        };
        if self.runs_in_a_terminal() {
            return Err(failed(
                "tether join runs in a terminal on this Mac. Stop it there with Control-C first.",
            ));
        }
        if !yes {
            let text = format!(
                "This Mac leaves the fleet at {}, and whoever uses one of its devices loses it. The devices themselves stay as they are.\n",
                record.hub
            );
            let answer = (!json).then(|| self.person.confirm(&text, "Leave? [y/N] "));
            match answer.flatten() {
                Some(true) => {}
                Some(false) => {
                    println!("Nothing was changed.");
                    return Ok(exit::OK);
                }
                None => {
                    return Err(usage(
                        "Nothing was changed: nobody is at a terminal to say yes. Run it again with --yes.",
                    ));
                }
            }
        }
        self.remove_service().map_err(failed)?;
        Record::delete(&self.folder).map_err(failed)?;
        if json {
            print_json(
                &json!({"left": true, "hub": record.hub, "host": {"id": record.id, "name": record.name}}),
            );
        } else {
            println!(
                "This Mac has left the fleet. The hub still lists “{}” as not connected until an administrator removes it: Settings ▸ Hub on the fleet page, or tether hub host remove {} on the hub's computer.",
                record.name, record.id
            );
        }
        Ok(exit::OK)
    }
}

fn is_among(ids: &[String], id: &str) -> bool {
    ids.iter().any(|other| other == id)
}

/// What a Mac offers and allows, in two lines.
fn offered(choice: &Choice, found: &Found) -> String {
    let name = |id: &String| {
        (found.devices.iter().find(|device| device.id == *id))
            .map_or_else(|| id.clone(), |device| device.name.clone())
    };
    let devices = match choice.devices.as_slice() {
        [] => "all its simulators and emulators".to_owned(),
        ids @ ([_] | [_, _] | [_, _, _]) => ids.iter().map(name).collect::<Vec<_>>().join(", "),
        ids => format!("{} devices", ids.len()),
    };
    let allowed = if choice.allowed.is_empty() {
        "nothing more".to_owned()
    } else {
        choice.allowed.join(", ")
    };
    format!("It offers {devices}.\nAllowed: {allowed}.")
}
