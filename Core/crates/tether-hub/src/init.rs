//! `init`: the first setup of a hub in one command. It asks where people will open the hub and
//! how it is reached there, whether this Mac lends its devices, whether both run as services, and
//! for the first administrator; shows what it will do and the same setup as one command; and then
//! does it: the administrator, the settings file and, when asked, the service.
//!
//! Everything is asked and checked before anything is written, so stopping at a question leaves
//! no trace. Once it writes, the order is what keeps a stopped setup safe:
//!
//! 1. a marker in the state folder that says a setup has begun,
//! 2. the administrator, in the same way `admin init` creates it,
//! 3. the settings file, through the code and the checks of `config set`,
//! 4. the marker goes, and only then is a service installed.
//!
//! So settings that open the hub to other people never exist without the administrator who owns
//! it, and a folder with the marker is one that `init` continues.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use tether_hub_link::settings::Source;
use tether_service::command::{Problem, check_private_file};
use tether_service::environment::REQUIRE_DEVICE_POOLS;
use tether_service::ops::quoted;

use crate::accounts::{self, open_owner};
use crate::command::{Settings, for_the_operator};
use crate::origin::{Origin, is_loopback_name};
use crate::prompt::{Ask, Terminal};
use crate::settings::{self, FILE};
use crate::store::{Fleet, StateDir, write_json};

/// Its own options, and whether each takes a value. Every setting of the hub's table is an
/// option too.
pub const OPTIONS: &[(&str, bool)] = &[
    ("admin-email", true),
    ("admin-password-file", true),
    ("join", false),
    ("service", false),
    ("yes", false),
    ("force", false),
];

/// The settings it asks for. The rest of the table is taken as given, or left at its default.
const ASKED: [&str; 3] = ["public-origin", "https", "listen"];

/// In the state folder while a setup is under way.
const MARKER: &str = ".init-unfinished";

const NOTHING: &str = "Nothing was changed.";

/// What the options of `init` say, besides the hub's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Init {
    pub admin_email: Option<String>,
    /// A private file that holds the first administrator's password. There is no option or
    /// variable for the password itself.
    pub admin_password_file: Option<PathBuf>,
    /// This Mac joins the hub.
    pub join: bool,
    /// Install the service.
    pub service: bool,
    /// Ask nothing that has a default, and go ahead.
    pub yes: bool,
    /// Replace the settings of a hub that is set up already.
    pub force: bool,
}

impl Init {
    /// Reads the words after `init`: options only.
    pub fn parse(words: &[impl AsRef<str>]) -> Result<Self, String> {
        let mut init = Self::default();
        let mut words = words.iter().map(AsRef::as_ref);
        while let Some(word) = words.next() {
            let mut value = || {
                words
                    .next()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{word} needs a value."))
            };
            match word {
                "--admin-email" => init.admin_email = Some(value()?),
                "--admin-password-file" => {
                    init.admin_password_file = Some(PathBuf::from(value()?));
                }
                "--join" => init.join = true,
                "--service" => init.service = true,
                "--yes" => init.yes = true,
                "--force" => init.force = true,
                _ => return Err(format!("init takes options only, and not “{word}”.")),
            }
        }
        Ok(init)
    }
}

/// The program `init` runs in.
pub struct Front<'a> {
    /// What the person typed before `init`: `tether hub` or `tether-hub`.
    pub program: &'a str,
    /// Whether a hub of this program can join the Mac it runs on.
    pub joins: bool,
    /// Runs the program's own `service` command with these words and returns its exit status.
    pub install: &'a dyn Fn(&[String]) -> i32,
}

/// Runs `init` with the person at this terminal, if there is one.
pub fn run(
    init: &Init,
    settings: &Settings,
    front: &Front,
    out: &mut impl Write,
) -> Result<(), Problem> {
    let mut terminal = Terminal::open();
    let ask = terminal.as_mut().map(|terminal| terminal as &mut dyn Ask);
    let variable = |name: &str| match name {
        REQUIRE_DEVICE_POOLS => crate::fleet::pools_required().then(String::new),
        _ => std::env::var(name).ok(),
    };
    run_with(init, settings, front, &variable, ask, out)
}

/// What a state folder holds already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Found {
    settings: bool,
    /// Someone who can sign in as administrator.
    admin: bool,
    /// The hub of `tether lend`: it has an owner, who has no address and no password yet.
    lent: bool,
    /// Macs or shared join links.
    used: bool,
    /// A setup began here and did not finish.
    unfinished: bool,
}

impl Found {
    fn look(folder: &Path, require_pools: bool) -> Result<Self, String> {
        settings::own_folder(folder)?;
        let fleet: Fleet = crate::check_saved_state_for(folder, require_pools)?;
        Ok(Self {
            settings: existing_settings(&settings::path(folder))?,
            admin: !open_owner::awaits_administrator(&fleet),
            lent: fleet.team.has_open_owner(),
            used: !fleet.hosts.is_empty() || !fleet.invites.is_empty(),
            unfinished: folder.join(MARKER).symlink_metadata().is_ok(),
        })
    }

    /// Whether `init` may work on this folder, or why not.
    fn permit(self, force: bool, folder: &Path, front: &Front, named: &str) -> Result<(), String> {
        // What `tether lend` left to do is what `init` asks for, so it needs no --force.
        let set_up = !self.lent && (self.admin || self.used || self.settings);
        if set_up && !self.unfinished && !force {
            return Err(format!(
                "{} is set up already. {NOTHING} To replace its settings alone, run {} init again with --force: the old file stays beside the new one, and accounts, Macs and data are left as they are. For another hub, give another --state-dir.",
                folder.display(),
                front.program
            ));
        }
        if self.used && !self.admin && !self.lent {
            // An administrator ends the shared links, which is a choice of its own.
            return Err(format!(
                "The hub in {} has Macs or join links but no administrator. {NOTHING} Create the administrator first with {} admin init{named}, which ends the join links, then run this command again.",
                folder.display(),
                front.program
            ));
        }
        Ok(())
    }
}

/// The first administrator, as given and checked.
struct Administrator {
    email: String,
    password: String,
}

/// Everything decided, before anything is written.
struct Plan {
    folder: PathBuf,
    found: Found,
    require_pools: bool,
    /// A file replaced during confirmation can leave every flag in `found` unchanged.
    previous: settings::Fingerprint,
    /// The settings the file will hold.
    values: BTreeMap<String, String>,
    /// Those and what the environment adds, as the hub will read them.
    settings: Settings,
    administrator: Option<Administrator>,
    join: bool,
    service: bool,
    /// `--https` was chosen, and its certificate is still to be imported or issued.
    needs_certificate: bool,
    reach: Reach,
}

/// [`run`] with the answers of `ask`; None when nobody is there to answer.
fn run_with(
    init: &Init,
    settings: &Settings,
    front: &Front,
    variable: &dyn Fn(&str) -> Option<String>,
    ask: Option<&mut dyn Ask>,
    out: &mut impl Write,
) -> Result<(), Problem> {
    let named = settings
        .named_folder()
        .map(|folder| {
            format!(
                " --state-dir {}",
                quoted(&absolute(folder).to_string_lossy())
            )
        })
        .unwrap_or_default();
    let written = |error: std::io::Error| Problem::Failed(error.to_string());
    let mut nobody = Nobody;
    let there = ask.is_some();
    let ask: &mut dyn Ask = match ask {
        Some(ask) => ask,
        None => &mut nobody,
    };

    let plan = decide(init, settings, front, variable, there, ask, &named)?;
    write!(out, "{}", plan.text(front)).map_err(written)?;
    if !init.yes {
        write!(out, "{}", plan.command(front, init, &named)).map_err(written)?;
    }
    out.flush().map_err(written)?;
    if !init.yes && !yes(ask, "Go ahead? [y/N] ")? {
        return Err(Problem::Failed(NOTHING.to_owned()));
    }
    if plan.service {
        plan.service_environment(variable)?;
    }
    let kept = plan.apply(out).map_err(|error| {
        Problem::Failed(format!(
            "{error}\nThe setup is not finished. Once that is settled, run {} init{named} again and it continues.",
            front.program
        ))
    })?;
    if let Some(kept) = kept {
        writeln!(out, "The settings from before are in {}.", kept.display()).map_err(written)?;
    }
    if plan.service {
        let install = plan.install_words();
        writeln!(out).and_then(|()| out.flush()).map_err(written)?;
        if (front.install)(&install) != 0 {
            return Err(Problem::Failed(format!(
                "The hub is set up, but its service does not run. Once the reason above is settled, run:\n  {} service {}",
                front.program,
                command_line(&install)
            )));
        }
    }
    write!(out, "{}", plan.next(front, &named)).map_err(written)
}

/// Nobody: every question ends the command. [`decide`] names the missing options before it
/// asks, so this is never what a person reads.
struct Nobody;

impl Ask for Nobody {
    fn say(&mut self, _: &str) {}

    fn line(&mut self, _: &str) -> Result<String, String> {
        Err("Run init in a terminal, or give every option it needs.".to_owned())
    }

    fn hidden(&mut self, question: &str) -> Result<String, String> {
        self.line(question)
    }
}

/// Asks for what is missing and checks it all. It writes nothing.
fn decide(
    init: &Init,
    settings: &Settings,
    front: &Front,
    variable: &dyn Fn(&str) -> Option<String>,
    there: bool,
    ask: &mut dyn Ask,
    named: &str,
) -> Result<Plan, Problem> {
    let Some(folder) = settings.state_dir.as_deref().map(absolute) else {
        return Err(Problem::Usage(
            "Give a folder for the hub's state with --state-dir.".to_owned(),
        ));
    };
    if init.join && !front.joins {
        return Err(Problem::Usage(
            "--join needs the tether program on the Mac that joins: tether hub init --join."
                .to_owned(),
        ));
    }
    let mut values = given(settings)?;
    let previous = settings::fingerprint(&folder);
    let require_pools = variable(REQUIRE_DEVICE_POOLS).is_some();
    let found = Found::look(&folder, require_pools)?;
    found.permit(init.force, &folder, front, named)?;
    if found.lent || (found.unfinished && !init.force) {
        // The administrator may already have replaced the open owner when setup stopped.
        // Keep the existing settings unless the operator gives a replacement.
        for (key, value) in settings::read(&folder).map_err(Problem::Failed)? {
            values.entry(key).or_insert(value);
        }
    }
    if !there {
        let missing: Vec<&str> = [
            ("--admin-email", !found.admin && init.admin_email.is_none()),
            (
                "--admin-password-file",
                !found.admin && init.admin_password_file.is_none(),
            ),
            ("--yes", !init.yes),
        ]
        .into_iter()
        .filter_map(|(option, missing)| missing.then_some(option))
        .collect();
        if !missing.is_empty() {
            return Err(Problem::Usage(format!(
                "Nobody is at a terminal to answer, so give {} as well. {NOTHING}",
                missing.join(", ")
            )));
        }
    }
    // A file that cannot be used is found before the first question.
    let password = match &init.admin_password_file {
        Some(file) if !found.admin => Some(password_in(file)?),
        _ => None,
    };
    let email = match &init.admin_email {
        Some(email) if !found.admin => {
            Some(accounts::address(email).map_err(|error| Problem::Usage(error.to_string()))?)
        }
        _ => None,
    };

    let asks = there && !init.yes;
    let reach = if asks {
        ask_address(ask, &mut values)?
    } else {
        Reach::Settings
    };
    let mut effective = settings.clone().with_file_values(values.clone());
    for (key, value) in &values {
        effective.set_option(key, value.clone());
    }
    let (needs_certificate, public) = check(&effective, &folder)?;
    // The environment can make two limits agree for this shell even when the
    // file alone would be refused by the writer after administrator setup.
    (settings::SETTINGS.together)(&|key| {
        values
            .get(key)
            .map(|value| (value.clone(), settings::SETTINGS.label(key)))
    })
    .map_err(|why| Problem::Usage(format!("{why} {NOTHING}")))?;
    if needs_certificate && init.service {
        // The import needs the state folder, which this refusal must not leave behind.
        return Err(Problem::Failed(format!(
            "The hub cannot start with --https before it has a certificate. {NOTHING} Run this command without --service: it says how to import the certificate and then install the service."
        )));
    }

    let join = init.join
        || asks && front.joins && yes(ask, "Should this Mac lend its devices to the hub? [y/N] ")?;
    if asks && needs_certificate {
        ask.say("The hub can become a service once it has its certificate.");
    }
    let service = init.service
        || asks
            && !needs_certificate
            && yes(
                ask,
                if join {
                    "Run the hub and this Mac as services, now and at every login? [y/N] "
                } else {
                    "Run the hub as a service, now and at every login? [y/N] "
                },
            )?;
    let administrator = if found.admin {
        None
    } else {
        Some(Administrator {
            email: match email {
                Some(email) => email,
                None => ask_until(ask, "Email of the first administrator: ", |text| {
                    accounts::address(text).map_err(|error| error.to_string())
                })?,
            },
            password: match password {
                Some(password) => password,
                None => ask_password(ask)?,
            },
        })
    };

    let plan = Plan {
        folder,
        found,
        require_pools,
        previous,
        values,
        settings: effective,
        administrator,
        join,
        service,
        needs_certificate,
        reach,
    };
    if plan.service {
        plan.check_service(front, variable, public.as_ref())?;
    } else {
        crate::mail::from_environment(public.as_ref(), variable)
            .map_err(|why| Problem::Failed(format!("{why} {NOTHING}")))?;
    }
    Ok(plan)
}

/// The settings the options gave, and the ones `init` would ask for that a variable gave. What
/// else the environment holds stays there: it is this shell's, and wins over the file anyway.
fn given(settings: &Settings) -> Result<BTreeMap<String, String>, Problem> {
    let mut values = BTreeMap::new();
    for (key, value, source) in settings.given() {
        if source != Source::Option && !ASKED.contains(&key) {
            continue;
        }
        let setting = settings::known(key).map_err(Problem::Usage)?;
        if !setting.file {
            return Err(Problem::Usage(format!(
                "--{key} cannot be kept in the settings file. Give it to serve instead."
            )));
        }
        (setting.check)(value, &setting.option()).map_err(Problem::Usage)?;
        let value = if setting.path {
            absolute(Path::new(value)).to_string_lossy().into_owned()
        } else {
            value.to_owned()
        };
        values.insert(key.to_owned(), value);
    }
    Ok(values)
}

/// Where people open the hub.
enum Place {
    Here,
    Network,
    Public,
}

/// How the hub is reached at an address of its own, as far as the settings do not say it. It
/// decides which commands the next steps name, and is written nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    /// The settings say it all.
    Settings,
    /// `--https` with a certificate the hub's own command issues and renews.
    Renewed,
    /// An SSH tunnel whose settings file does not exist yet.
    TunnelToCome,
}

/// What answers at the hub's public address.
enum Way {
    Proxy,
    Imported,
    Renewed,
    Tunnel,
}

/// Where people will open the hub and how it is reached there.
fn ask_address(ask: &mut dyn Ask, values: &mut BTreeMap<String, String>) -> Result<Reach, Problem> {
    if !values.contains_key("public-origin") {
        ask.say("Where will people open the hub?\n  1  only this computer\n  2  this network\n  3  a public address");
        let place = ask_until(ask, "Choose 1, 2 or 3 [1]: ", |answer| match answer {
            "" | "1" => Ok(Place::Here),
            "2" => Ok(Place::Network),
            "3" => Ok(Place::Public),
            _ => Err("Answer 1, 2 or 3.".to_owned()),
        })?;
        match place {
            Place::Here => return Ok(Reach::Settings),
            Place::Network => return ask_network(ask, values),
            Place::Public => ask_needed(
                ask,
                values,
                "public-origin",
                "The address people open, such as https://fleet.example.com: ",
                None,
            )?,
        }
    }
    let shared = values
        .get("public-origin")
        .and_then(|text| Origin::parse(text))
        .is_some_and(|origin| origin.secure && !is_loopback_name(&origin.host));
    let reached = ["https", "listen", "tunnel"]
        .iter()
        .any(|key| values.contains_key(*key));
    if !shared || reached {
        return Ok(Reach::Settings);
    }
    ask.say("How is the hub reached there?\n  1  through a reverse proxy you run\n  2  directly, with a certificate of your own\n  3  directly, with a certificate that is renewed by itself (Let's Encrypt, over DNS)\n  4  through an SSH tunnel to a server of yours");
    let named = named_origin(values);
    let front = ask_until(ask, "Choose 1, 2, 3 or 4 [1]: ", |answer| match answer {
        "" | "1" => Ok(Way::Proxy),
        "2" => Ok(Way::Imported),
        "3" if named => Ok(Way::Renewed),
        "3" => Err(
            "Such a certificate is for a name, and the address is an IP. Choose 1, 2 or 4."
                .to_owned(),
        ),
        "4" => Ok(Way::Tunnel),
        _ => Err("Answer 1, 2, 3 or 4.".to_owned()),
    })?;
    match front {
        Way::Proxy => {
            ask_setting(
                ask,
                values,
                "listen",
                "The address the proxy reaches the hub at [127.0.0.1:48640, for a proxy on this computer]: ",
            )?;
            Ok(Reach::Settings)
        }
        Way::Imported => {
            ask_https(ask, values)?;
            Ok(Reach::Settings)
        }
        Way::Renewed => {
            ask_https(ask, values)?;
            Ok(Reach::Renewed)
        }
        Way::Tunnel => ask_tunnel(ask, values),
    }
}

/// Whether the public address is a name, which a certificate from DNS-01 needs.
fn named_origin(values: &BTreeMap<String, String>) -> bool {
    values
        .get("public-origin")
        .and_then(|text| Origin::parse(text))
        .is_some_and(|origin| {
            let host = origin.host.trim_matches(['[', ']']);
            host.contains('.') && host.parse::<std::net::IpAddr>().is_err()
        })
}

/// The private address the hub serves HTTPS on itself.
fn ask_https(ask: &mut dyn Ask, values: &mut BTreeMap<String, String>) -> Result<(), Problem> {
    let found = network_address().map(|address| address.to_string());
    let default = found
        .as_ref()
        .map(|address| format!(" [{address}]"))
        .unwrap_or_default();
    ask_needed(
        ask,
        values,
        "https",
        &format!("This computer's private IP address on that network{default}: "),
        found.as_deref(),
    )
}

/// The settings file of the SSH tunnel, checked as `serve` reads it, or none yet: the hub refuses
/// a file that is not there, so the setting is then left for the next steps.
fn ask_tunnel(ask: &mut dyn Ask, values: &mut BTreeMap<String, String>) -> Result<Reach, Problem> {
    let origin = values.get("public-origin").cloned().unwrap_or_default();
    let file = ask_until(
        ask,
        "The tunnel's settings file [none yet: the next steps say how to add it]: ",
        |text| {
            if text.is_empty() {
                return Ok(None);
            }
            let file = absolute(Path::new(text)).to_string_lossy().into_owned();
            let settings = Settings::default()
                .with_option("public-origin", origin.as_str())
                .with_option("tunnel", file.as_str());
            crate::access::tunnel::check_files(&settings)?;
            Ok(Some(file))
        },
    )?;
    let Some(file) = file else {
        return Ok(Reach::TunnelToCome);
    };
    values.insert("tunnel".to_owned(), file);
    Ok(Reach::Settings)
}

/// The hub serves this network itself, over HTTPS: there is no other way for other computers to
/// reach it without a proxy.
fn ask_network(ask: &mut dyn Ask, values: &mut BTreeMap<String, String>) -> Result<Reach, Problem> {
    ask.say("The hub serves HTTPS there itself, with a certificate. For a reverse proxy or a tunnel instead, choose a public address.");
    if !values.contains_key("https") {
        ask_https(ask, values)?;
    }
    let address = values.get("https").cloned().unwrap_or_default();
    let host = if address.contains(':') {
        format!("[{address}]")
    } else {
        address
    };
    let default = format!("https://{host}:8443");
    loop {
        ask_needed(
            ask,
            values,
            "public-origin",
            &format!("The address people open on this network [{default}]: "),
            Some(&default),
        )?;
        let secure = values
            .get("public-origin")
            .and_then(|text| Origin::parse(text))
            .is_some_and(|origin| origin.secure);
        if secure {
            break;
        }
        values.remove("public-origin");
        ask.say("Use an https:// address: the hub serves this network over HTTPS.");
    }
    if !named_origin(values) {
        // Only a name gets a certificate that is renewed by itself.
        return Ok(Reach::Settings);
    }
    ask.say("Which certificate does the hub use?\n  1  one of your own\n  2  one that is renewed by itself (Let's Encrypt, over DNS)");
    ask_until(ask, "Choose 1 or 2 [1]: ", |answer| match answer {
        "" | "1" => Ok(Reach::Settings),
        "2" => Ok(Reach::Renewed),
        _ => Err("Answer 1 or 2.".to_owned()),
    })
}

/// This computer's private address on its network, to offer as the default. Choosing the route
/// sends no packet.
fn network_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip().to_string();
    crate::access::listener::bind_address(&address)
        .ok()
        .filter(|address| !address.is_loopback())
}

/// Asks for one setting until it is one, or nothing.
fn ask_setting(
    ask: &mut dyn Ask,
    values: &mut BTreeMap<String, String>,
    key: &str,
    question: &str,
) -> Result<(), Problem> {
    let setting = settings::known(key).map_err(Problem::Failed)?;
    let answer = ask_until(ask, question, |text| {
        if !text.is_empty() {
            (setting.check)(text, "That")?;
            suits(key, text)?;
        }
        Ok(text.to_owned())
    })?;
    if !answer.is_empty() {
        values.insert(key.to_owned(), answer);
    }
    Ok(())
}

/// Asks for a setting that cannot be left out; an empty answer takes `default`.
fn ask_needed(
    ask: &mut dyn Ask,
    values: &mut BTreeMap<String, String>,
    key: &str,
    question: &str,
    default: Option<&str>,
) -> Result<(), Problem> {
    let setting = settings::known(key).map_err(Problem::Failed)?;
    let answer = ask_until(ask, question, |text| {
        let text = if text.is_empty() {
            default.ok_or("Give an answer.")?
        } else {
            text
        };
        (setting.check)(text, "That")?;
        suits(key, text)?;
        Ok(text.to_owned())
    })?;
    values.insert(key.to_owned(), answer);
    Ok(())
}

/// What the hub would refuse about an answer once it starts, said while it can be answered again.
fn suits(key: &str, text: &str) -> Result<(), String> {
    match key {
        "https" => crate::access::listener::bind_address(text)
            .map(|_| ())
            .map_err(str::to_owned),
        "public-origin"
            if Origin::parse(text)
                .is_some_and(|origin| !origin.secure && !is_loopback_name(&origin.host)) =>
        {
            Err("Use an https:// address: over http:// passwords and invite links would cross the network in the clear.".to_owned())
        }
        _ => Ok(()),
    }
}

/// Asks until `read` takes the answer, saying each time what is wrong with it.
fn ask_until<T>(
    ask: &mut dyn Ask,
    question: &str,
    read: impl Fn(&str) -> Result<T, String>,
) -> Result<T, Problem> {
    loop {
        let answer = ask.line(question).map_err(stopped)?;
        match read(&answer) {
            Ok(value) => return Ok(value),
            Err(why) => ask.say(&why),
        }
    }
}

fn ask_password(ask: &mut dyn Ask) -> Result<String, Problem> {
    loop {
        let password = ask
            .hidden("Password (at least 8 characters): ")
            .map_err(stopped)?;
        if let Err(why) = accounts::check_password(&password) {
            ask.say(&why.to_string());
            continue;
        }
        if ask.hidden("The same password again: ").map_err(stopped)? == password {
            return Ok(password);
        }
        ask.say("Those were two different passwords.");
    }
}

fn yes(ask: &mut dyn Ask, question: &str) -> Result<bool, Problem> {
    ask_until(ask, question, |answer| {
        match answer.to_lowercase().as_str() {
            "y" | "yes" => Ok(true),
            "" | "n" | "no" => Ok(false),
            _ => Err("Answer y or n.".to_owned()),
        }
    })
}

/// Nobody answers any more; nothing was written yet.
fn stopped(why: String) -> Problem {
    Problem::Failed(format!("{why} {NOTHING}"))
}

/// The password in a private file: its one line, without the line's end.
fn password_in(file: &Path) -> Result<String, Problem> {
    let what = "The password file";
    check_private_file(file, what)?;
    let text = tether_service::files::read_own(file, 4096)?
        .ok_or_else(|| format!("{what} {} is gone.", file.display()))?;
    let password = text.strip_suffix('\n').unwrap_or(&text);
    let password = password.strip_suffix('\r').unwrap_or(password);
    if password.contains(['\n', '\r']) {
        return Err(Problem::Failed(format!(
            "{what} {} must hold the password alone, on one line.",
            file.display()
        )));
    }
    accounts::check_password(password)
        .map_err(|error| Problem::Failed(format!("{what} {}: {error}", file.display())))?;
    Ok(password.to_owned())
}

/// Check the settings before taking an address. Return whether the hub still needs a
/// certificate and the public origin used to prepare mail.
fn check(settings: &Settings, folder: &Path) -> Result<(bool, Option<Origin>), Problem> {
    let config = settings
        .hub_config(std::env::current_exe().ok().as_deref())
        .map_err(Problem::Usage)?;
    let public = crate::check_setup(&config).map_err(Problem::Usage)?;
    crate::access::tunnel::check_files(settings)?;
    if crate::access::listener::place(settings, &config)
        .map_err(Problem::Usage)?
        .is_none()
    {
        return Ok((false, public));
    }
    if !crate::access::has_certificate(folder) {
        return Ok((true, public));
    }
    crate::access::listener::ready(settings, &config)?;
    Ok((false, public))
}

fn import_command(front: &Front, settings: &Settings, named: &str) -> String {
    format!(
        "{} access import <chain.pem> <key.pem> --public-origin {}{named}",
        front.program,
        settings.get("public-origin").unwrap_or_default()
    )
}

/// The commands that get a certificate over DNS, from the check that contacts nobody to the
/// real request.
fn issue_commands(front: &Front, origin: &str, named: &str) -> String {
    ["dns-check", "issue --staging", "issue"]
        .map(|word| {
            format!(
                "\n     {} access {word} <dns.json> --public-origin {origin}{named}",
                front.program
            )
        })
        .concat()
}

fn command_line(words: &[String]) -> String {
    words
        .iter()
        .map(|word| quoted(word))
        .collect::<Vec<_>>()
        .join(" ")
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

impl Plan {
    /// Installation gets the folder, not the options that `init` will put in the file.
    /// Check both the shell used at install time and the variables saved in the unit.
    fn service_environment(
        &self,
        variable: &dyn Fn(&str) -> Option<String>,
    ) -> Result<tether_service::environment::Environment, Problem> {
        let unit = crate::service::new_environment(variable)
            .map_err(|why| Problem::Failed(format!("{why} {NOTHING}")))?;
        if self.require_pools != unit.kept.iter().any(|(key, _)| key == REQUIRE_DEVICE_POOLS) {
            return Err(Problem::Failed(format!(
                "{REQUIRE_DEVICE_POOLS} changed during setup. Review the service settings again. {NOTHING}"
            )));
        }
        let file = Settings::for_folder(&self.folder).with_file_values(self.values.clone());
        let install = file.clone().with_environment(variable);
        let saved = file.with_environment(|name| {
            unit.kept
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        });
        for setting in settings::TABLE {
            let Some(name) = setting.variable else {
                continue;
            };
            if setting.key == "state-dir" {
                continue;
            }
            let expected = self.settings.get(setting.key);
            for actual in [install.get(setting.key), saved.get(setting.key)] {
                if actual == expected
                    || setting.path
                        && actual.map(|path| absolute(Path::new(path)))
                            == expected.map(|path| absolute(Path::new(path)))
                {
                    continue;
                }
                return Err(Problem::Failed(format!(
                    "{name} would change the service's {} setting. Unset {name} or make it match the setup. {NOTHING}",
                    setting.key
                )));
            }
        }
        Ok(unit)
    }

    /// What would stop the service, found before anything is written.
    fn check_service(
        &self,
        front: &Front,
        variable: &dyn Fn(&str) -> Option<String>,
        public: Option<&Origin>,
    ) -> Result<(), Problem> {
        let nothing = |why: String| Problem::Failed(format!("{why} {NOTHING}"));
        tether_service::refuse_root(variable, &format!("{} init", front.program))
            .map_err(nothing)?;
        crate::service::check_health_port(&self.settings).map_err(nothing)?;
        let unit = self.service_environment(variable)?;
        crate::service::check_mail(public, Some(&unit.kept), variable).map_err(nothing)?;
        // The hub that runs on a folder with an administrator may be the service itself, which
        // its own command replaces in order.
        if !self.found.admin
            && !self.found.lent
            && let Some(taken) = crate::service::occupied(&self.settings)
        {
            return Err(nothing(format!("The hub cannot start: {taken}")));
        }
        Ok(())
    }

    fn listen(&self) -> String {
        self.settings
            .listen_address()
            .map(|address| address.to_string())
            .unwrap_or_default()
    }

    /// The address to open, as `serve` will record it.
    fn origin(&self) -> String {
        self.settings
            .get("public-origin")
            .and_then(Origin::parse)
            .map(|origin| origin.serialized())
            .unwrap_or_else(|| {
                let port = self
                    .settings
                    .listen_address()
                    .map_or(crate::DEFAULT_PORT, |address| address.port());
                format!("http://localhost:{port}")
            })
    }

    /// What will happen, for the person to agree to.
    fn text(&self, front: &Front) -> String {
        let mut rows = vec![
            ("State folder", self.folder.display().to_string()),
            ("People open", self.origin()),
        ];
        rows.push(match self.settings.get("https") {
            Some(ip) => ("HTTPS", format!("on {ip}, by the hub itself")),
            None => ("Listens on", format!("{}, plain HTTP", self.listen())),
        });
        for (key, value) in &self.values {
            if !ASKED.contains(&key.as_str()) {
                rows.push(("Setting", format!("{key} = {value}")));
            }
        }
        rows.push((
            "Administrator",
            match &self.administrator {
                Some(administrator) => administrator.email.clone(),
                None => "exists already and stays as it is".to_owned(),
            },
        ));
        if front.joins {
            let joins = if self.join {
                "joins the hub"
            } else {
                "does not join"
            };
            rows.push(("This Mac", joins.to_owned()));
        }
        rows.push((
            "Service",
            if self.service {
                "installed and started"
            } else {
                "not installed"
            }
            .to_owned(),
        ));
        if self.found.settings {
            rows.push((
                "Settings now",
                format!("replaced; the old {FILE} stays beside the new one"),
            ));
        }
        let mut text = if self.found.unfinished {
            "An earlier setup of this hub did not finish. It continues with:\n".to_owned()
        } else {
            "The hub will be set up like this:\n".to_owned()
        };
        for (name, value) in rows {
            text += &format!("  {name:<14}{value}\n");
        }
        text
    }

    /// The same setup as one command, to keep for another time. The password stays in a file.
    fn command(&self, front: &Front, init: &Init, named: &str) -> String {
        let mut command = format!("{} init{named}", front.program);
        for (key, value) in &self.values {
            command += &format!(" --{key} {}", quoted(value));
        }
        let mut note = "";
        if let Some(administrator) = &self.administrator {
            command += &format!(" --admin-email {}", quoted(&administrator.email));
            let file = match &init.admin_password_file {
                Some(file) => quoted(&absolute(file).to_string_lossy()),
                None => {
                    note =
                        "  <file> holds the password alone, on one line; only you may read it.\n";
                    "<file>".to_owned()
                }
            };
            command += &format!(" --admin-password-file {file}");
        }
        for (option, on) in [
            ("--join", self.join),
            ("--service", self.service),
            ("--force", init.force),
        ] {
            if on {
                command += " ";
                command += option;
            }
        }
        format!("The same as one command:\n  {command} --yes\n{note}")
    }

    /// Writes it all, in the order that is safe to stop. Returns where the old settings went.
    fn apply(&self, out: &mut impl Write) -> Result<Option<PathBuf>, String> {
        let state = self.settings.open_state()?;
        settings::own_folder(state.path())?;
        let _claim = if self.service && !self.found.admin && !self.found.lent {
            Some(crate::service::claim_folder(state.path())?)
        } else {
            None
        };
        let marker = state.path().join(MARKER);
        {
            let _lock = state.lock().map_err(|error| error.to_string())?;
            // Another setup may have run while this one asked.
            if Found::look(state.path(), self.require_pools)? != self.found
                || settings::fingerprint(state.path()) != self.previous
            {
                return Err(format!(
                    "Something else changed {} meanwhile.",
                    state.path().display()
                ));
            }
            write_json(
                &marker,
                &"A setup of this hub began and did not finish. Run init again to continue it.",
            )
            .map_err(|error| error.to_string())?;
        }
        if let Some(administrator) = &self.administrator {
            open_owner::set_up(&state, &administrator.email, &administrator.password)
                .map_err(for_the_operator)?;
            writeln!(out, "Created the administrator {}.", administrator.email)
                .map_err(|error| error.to_string())?;
        }
        let kept = write_settings(&state, self.previous, &self.values)?;
        // For the links and commands that `host add` prints before the hub has run.
        state
            .update(|fleet| {
                fleet.public_origin = Some(self.origin());
                Ok::<_, std::io::Error>(())
            })
            .map_err(|error| error.to_string())?;
        std::fs::remove_file(&marker)
            .map_err(|error| format!("Could not remove {}: {error}.", marker.display()))?;
        writeln!(
            out,
            "Wrote the settings to {}.",
            settings::path(state.path()).display()
        )
        .map_err(|error| error.to_string())?;
        Ok(kept)
    }

    /// The words after `service` that install this hub. Its settings are in the file, so the
    /// unit names only the folder.
    fn install_words(&self) -> Vec<String> {
        let mut words = vec!["install".to_owned()];
        if self.join {
            words.push("--join".to_owned());
        }
        if self.settings.named_folder().is_some() {
            words.push("--state-dir".to_owned());
            words.push(self.folder.to_string_lossy().into_owned());
        }
        words
    }

    /// What is left to do.
    fn next(&self, front: &Front, named: &str) -> String {
        let program = front.program;
        let origin = self.origin();
        let mut steps = Vec::new();
        if self.needs_certificate && self.reach == Reach::Renewed {
            steps.push(format!(
                "Get the certificate for {origin}. Write the DNS settings file (docs/fleet-access.md), check it, try it with the test authority, then ask for the real one:{}",
                issue_commands(front, &origin, named)
            ));
        } else if self.needs_certificate {
            steps.push(format!(
                "Import the certificate for {origin}:\n     {}",
                import_command(front, &self.settings, named)
            ));
        }
        if let Some(file) = self.settings.get("tunnel") {
            steps.push(format!(
                "Check the tunnel. This connects to nothing:\n     {program} access tunnel-check {} --public-origin {origin}{named}",
                quoted(file)
            ));
        } else if self.reach == Reach::TunnelToCome {
            let restart = if self.service {
                format!("\n     {program} service restart{named}")
            } else {
                String::new()
            };
            steps.push(format!(
                "Prepare the server and write the tunnel's settings file (docs/fleet-access.md), then check it and give it to the hub:\n     {program} access tunnel-check <tunnel.json> --public-origin {origin}{named}\n     {program} config set tunnel <tunnel.json>{named}{restart}"
            ));
        }
        if !self.service {
            if (self.found.admin || self.found.lent) && !self.found.unfinished {
                steps.push(format!(
                    "Restart the hub if it runs, for the new settings:\n     {program} service restart{named}"
                ));
            } else {
                let join = if self.join { " --join" } else { "" };
                steps.push(format!(
                    "Start the hub, here or as a service:\n     {program} serve{join}{named}\n     {program} service {}",
                    command_line(&self.install_words())
                ));
            }
        }
        if self.reach == Reach::Renewed {
            steps.push(format!(
                "Have the certificate renewed: let cron or another scheduler run this once a day:\n     {program} access renew <dns.json> --public-origin {origin}{named}"
            ));
        }
        steps.push(format!(
            "Add a Mac. This prints the command to run on that Mac, once:\n     {program} host add <name>{named}"
        ));
        let person = match &self.administrator {
            Some(administrator) => format!(" as {}", administrator.email),
            None => " as an administrator".to_owned(),
        };
        steps.push(format!(
            "Invite someone. Sign in{person} and use “Invite someone”:\n     {origin}/account"
        ));
        let mut text = if self.service {
            "\nThe hub is set up and running. Next:\n".to_owned()
        } else {
            "\nThe hub is set up. Next:\n".to_owned()
        };
        for (index, step) in steps.iter().enumerate() {
            text += &format!("  {}. {step}\n", index + 1);
        }
        text += &format!(
            "Check the hub on this computer at any time:\n     tether-fleet doctor hub --listen {}\n",
            self.listen()
        );
        text
    }
}

/// A damaged file of our own may be backed up and replaced with `--force`. Refuse other
/// files and links before assigning an administrator, even for a forced setup.
fn existing_settings(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(file) if !file.is_file() => Err(format!(
            "{} is not a regular file. Move it away first.",
            path.display()
        )),
        Ok(file) if file.uid() != tether_service::files::current_user() => {
            Err(format!("{} belongs to another user.", path.display()))
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(crate::store::failed("check", path, error).to_string()),
    }
}

/// Makes `values` the settings file, through the code and the checks of `config set`. A file with
/// other settings is kept beside it first; returns where.
fn write_settings(
    state: &StateDir,
    previous: settings::Fingerprint,
    values: &BTreeMap<String, String>,
) -> Result<Option<PathBuf>, String> {
    // Administrator setup took its own lock. Recheck the version before making a backup
    // and keep the same lock through the replacement.
    settings::own_folder(state.path())?;
    let lock = state.lock().map_err(|error| error.to_string())?;
    if settings::fingerprint(state.path()) != previous {
        return Err(format!(
            "{FILE} changed during setup. Review the new settings first."
        ));
    }
    let path = settings::path(state.path());
    let exists = existing_settings(&path)?;
    // An `init` that was stopped after this step wrote the same file.
    if exists && settings::read(state.path()).is_ok_and(|now| now == *values) {
        return Ok(None);
    }
    let kept = if exists { Some(keep(&path)?) } else { None };
    if exists && settings::read_keys(state.path(), &[]).is_err() {
        // A damaged file cannot be changed, only replaced, and its copy is safe by now.
        std::fs::remove_file(&path)
            .map_err(|error| format!("Could not replace {}: {error}.", path.display()))?;
    }
    settings::update_locked(
        state,
        &lock,
        |now| {
            now.clear();
            now.extend(values.clone());
            Ok(())
        },
        write_json,
    )?;
    Ok(kept)
}

/// Copies the settings file to a name of its own beside it, readable by its owner only.
fn keep(path: &Path) -> Result<PathBuf, String> {
    let failed =
        |error: std::io::Error| crate::store::failed("keep a copy of", path, error).to_string();
    let folder = path.parent().unwrap_or(Path::new("."));
    let mut copy = tempfile::Builder::new()
        .prefix(&format!(".{FILE}."))
        .tempfile_in(folder)
        .map_err(failed)?;
    let mut from = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(failed)?;
    let file = from.metadata().map_err(failed)?;
    if !file.is_file() || file.uid() != tether_service::files::current_user() {
        return Err(format!("{} changed during setup.", path.display()));
    }
    std::io::copy(&mut from, copy.as_file_mut()).map_err(failed)?;
    copy.as_file().sync_all().map_err(failed)?;
    let time = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    for number in 1..100 {
        let name = match number {
            1 => format!("{FILE}.{time}"),
            _ => format!("{FILE}.{time}.{number}"),
        };
        match copy.persist_noclobber(folder.join(&name)) {
            Ok(_) => return Ok(folder.join(name)),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                copy = error.file;
            }
            Err(error) => return Err(failed(error.error)),
        }
    }
    Err(format!(
        "There are too many copies of {} beside it.",
        path.display()
    ))
}

#[cfg(test)]
mod tests;
