//! The words of `tether service …`, `tether hub service …`, `tether-hub service …` and
//! `tether-fleet service …`, read the same way by every program. The program checks a service's
//! own options and says how to tell that it is up ([`Prepare`]); everything else happens here and
//! in [`crate::ops`].

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::environment;
use crate::files;
use crate::manager::Live;
use crate::ops::{self, Context, Install};
use crate::unit::{self, Installed};
use crate::{Home, Identity, Kind, Platform, Service, suffix_for};

/// Exit statuses, the same as the CLI's.
pub mod exit {
    pub const OK: i32 = 0;
    pub const FAILED: i32 = 1;
    pub const USAGE: i32 = 2;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Install,
    Status,
    Start,
    Stop,
    Restart,
    Logs,
    Print,
    Remove,
}

impl Verb {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "install" => Self::Install,
            "status" => Self::Status,
            "start" => Self::Start,
            "stop" => Self::Stop,
            "restart" => Self::Restart,
            "logs" => Self::Logs,
            "print" => Self::Print,
            "remove" | "uninstall" => Self::Remove,
            _ => return None,
        })
    }

    /// Whether the verb passes the service's own options on to the program.
    fn takes_options(self) -> bool {
        matches!(self, Self::Install | Self::Print)
    }
}

/// What the words asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    /// The kinds the verb works on; `status` without one means all of them.
    pub kinds: Vec<Kind>,
    pub force: bool,
    pub system: bool,
    pub json: bool,
    pub lines: usize,
    pub follow: bool,
    pub log: bool,
    /// `--state-dir`: picks one of several installed services of a kind (and, for `install`,
    /// is also an option of the program).
    pub state_dir: Option<String>,
    /// The program's own options, for `install` and `print`, as they were given.
    pub options: Vec<String>,
}

/// Reads the words after `service`. `only` is the kind a program serves alone (`tether-hub`,
/// `tether-fleet`).
pub fn parse(words: &[String], only: Option<Kind>) -> Result<Request, String> {
    let mut words = words.iter();
    let verb_word = words
        .next()
        .ok_or("Name what to do: install, status, start, stop, restart, logs, print or remove.")?;
    let verb =
        Verb::parse(verb_word).ok_or_else(|| format!("Unknown service command “{verb_word}”."))?;
    let mut request = Request {
        verb,
        kinds: Vec::new(),
        force: false,
        system: false,
        json: false,
        lines: 50,
        follow: false,
        log: false,
        state_dir: None,
        options: Vec::new(),
    };
    let mut first = true;
    while let Some(word) = words.next() {
        // `tether-hub service install hub …`: the program serves one kind, and naming it again
        // right after the verb is allowed, as the guides write it.
        if std::mem::take(&mut first) && only.is_some_and(|kind| kind.word() == word) {
            continue;
        }
        let (flag, inline) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (word.as_str(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| words.next().cloned())
                .ok_or_else(|| format!("{name} needs a value."))
        };
        match flag {
            "--force" if matches!(verb, Verb::Install | Verb::Remove) => request.force = true,
            "--system" if verb == Verb::Print => request.system = true,
            "--json" if verb == Verb::Status => request.json = true,
            "--follow" | "-f" if verb == Verb::Logs => request.follow = true,
            "--log" if verb == Verb::Remove => request.log = true,
            "--lines" | "-n" if verb == Verb::Logs => {
                let text = value("--lines")?;
                request.lines = text
                    .parse()
                    .ok()
                    .filter(|lines| (1..=100_000).contains(lines))
                    .ok_or_else(|| {
                        format!("--lines takes a count from 1 to 100000, not “{text}”.")
                    })?;
            }
            "--state-dir" if verb != Verb::Status => {
                let folder = value("--state-dir")?;
                if verb.takes_options() {
                    request
                        .options
                        .extend(["--state-dir".to_owned(), folder.clone()]);
                }
                request.state_dir = Some(folder);
            }
            _ if request.kinds.is_empty() && only.is_none() && !word.starts_with('-') => {
                let kind = Kind::parse(word).ok_or_else(|| {
                    format!("Unknown service “{word}”: name hub, mac or workers.")
                })?;
                request.kinds.push(kind);
            }
            _ if verb.takes_options() => request.options.push(word.clone()),
            _ => return Err(format!("{verb_word} takes no option {word}.")),
        }
    }
    if let Some(kind) = only {
        request.kinds = vec![kind];
    }
    if request.kinds.is_empty() {
        if verb == Verb::Status {
            request.kinds = Kind::ALL.to_vec();
        } else {
            return Err(format!(
                "Name the service to {verb_word}: hub, mac or workers."
            ));
        }
    }
    Ok(request)
}

/// What a program says about the service it would install.
pub struct Prepared<'a> {
    /// The program's stable path.
    pub program: PathBuf,
    /// Its arguments, every path absolute.
    pub arguments: Vec<String>,
    /// What runs, for people: "the hub on http://127.0.0.1:48640".
    pub what: String,
    /// Whether it answers yet; the reason when it does not.
    pub ready: Box<dyn FnMut() -> Result<(), String> + 'a>,
    /// What only the person can do for this kind.
    pub notes: Vec<String>,
    /// The state folder the service uses, and the default one, for the name's suffix.
    pub state: Option<PathBuf>,
    pub default_state: Option<PathBuf>,
    /// What the service has to reach after it answers, read from what it prints.
    pub goal: Option<ops::Goal>,
    /// A line it prints once it runs, the sign of life in place of `ready` when it answers
    /// nowhere.
    pub started_by: Option<&'static str>,
    /// What already answers where the service will, asked before the unit loads.
    pub occupied: Box<dyn FnMut() -> Option<String> + 'a>,
}

/// What a program is told when it checks a service's options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Situation {
    /// `print`: check only what can be checked without creating or changing anything.
    pub print_only: bool,
    /// `print --system`: the unit runs as another user, maybe on another machine, so none of
    /// this person's files tell anything about it.
    pub system: bool,
    /// The processes of the installed services of this kind that run now: an update finds them
    /// (or the daemon one of them started) on the socket it checks, and that is no conflict.
    pub running: Vec<u32>,
    /// The program an installed service will run. Its bundled files can differ from
    /// those beside the command asking to start or restart it.
    pub installed_program: Option<PathBuf>,
    /// `start` and `restart`: the environment in the installed unit, which the service runs
    /// with, whatever the person's shell says today.
    pub environment: Option<Vec<(String, String)>>,
}

impl Situation {
    /// The variable as the service sees it: from its unit once it is installed, with the home
    /// folder every service has; before that from `shell`, which `install` copies.
    pub fn variable(&self, name: &str, shell: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        match &self.environment {
            Some(unit) if name != "HOME" => unit
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone()),
            _ => shell(name),
        }
    }
}

/// Why a service's options cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The words or options are wrong: exit status 2, as for any wrong command line.
    Usage(String),
    /// They are right, but something on this machine stands in the way: exit status 1.
    Failed(String),
}

impl Problem {
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::Failed(message) => message,
        }
    }

    /// The exit status that goes with it.
    pub fn status(&self) -> i32 {
        match self {
            Self::Usage(_) => exit::USAGE,
            Self::Failed(_) => exit::FAILED,
        }
    }
}

impl From<String> for Problem {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Checks a kind's options and says how to run it.
pub type Prepare<'a> =
    dyn Fn(Kind, &[String], &Situation) -> Result<Prepared<'static>, Problem> + 'a;

/// The processes of the installed services of `kind` that run now.
pub fn running(context: &Context, kind: Kind) -> Vec<u32> {
    let manager = context.manager();
    context
        .installed(kind)
        .iter()
        .filter_map(|service| manager.query(&context.id(service)).running())
        .collect()
}

/// How an installed service shows that it is up, from the options in its unit.
pub fn sign(
    context: &Context,
    kind: Kind,
    installed: &Installed,
    prepare: &Prepare,
) -> Result<ops::Sign<'static>, String> {
    let options = own_options(kind, &installed.arguments);
    let situation = Situation {
        running: running(context, kind),
        installed_program: Some(installed.program.clone()),
        environment: Some(installed.environment.clone()),
        ..Situation::default()
    };
    let prepared =
        prepare(kind, &options, &situation).map_err(|problem| problem.message().to_owned())?;
    Ok(ops::Sign {
        ready: prepared.ready,
        started_by: prepared.started_by,
        goal: prepared.goal,
        occupied: prepared.occupied,
    })
}

/// Runs a parsed request on this machine and returns the exit status. Messages go to `out` and
/// failures to `err`. `identity` is the build the program belongs to; `None` takes it from
/// `TETHER_BUNDLE_ID`.
/// `command` is what the person typed (`tether service`), for the commands messages name.
pub fn run(
    request: &Request,
    prepare: &Prepare,
    identity: Option<Identity>,
    command: &str,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let variable = |name: &str| std::env::var(name).ok();
    if let Err(message) = crate::refuse_root(variable, command) {
        let _ = writeln!(err, "{message}");
        return exit::FAILED;
    }
    let Some(home) = Home::from_environment(variable) else {
        let _ = writeln!(
            err,
            "HOME is not set to an absolute folder, so there is no place for the service."
        );
        return exit::FAILED;
    };
    let context = Context {
        platform: Platform::current(),
        home,
        identity: identity.unwrap_or_else(|| Identity::from_environment(variable)),
        system: &Live,
        user: crate::user_name(variable),
        command: command.to_owned(),
    };
    let names: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    run_in(&context, request, prepare, &names, &variable, out, err)
}

/// [`run`] for a given machine and environment.
pub fn run_in(
    context: &Context,
    request: &Request,
    prepare: &Prepare,
    names: &[String],
    variable: &dyn Fn(&str) -> Option<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let result = match request.verb {
        Verb::Status => match ops::status(context, &request.kinds, request.json, out) {
            Ok(true) => return exit::OK,
            Ok(false) => return exit::FAILED,
            Err(message) => Err(message),
        },
        Verb::Install | Verb::Print => {
            match install_or_print(context, request, prepare, names, variable, out, err) {
                Ok(()) => return exit::OK,
                Err(problem) => {
                    let _ = writeln!(err, "{}", problem.message());
                    return problem.status();
                }
            }
        }
        verb => {
            let kind = request.kinds[0];
            let suffix = request
                .state_dir
                .as_deref()
                .map(|folder| state_suffix(context, kind, folder));
            // `start` and `restart` wait for the sign of life `install` waits for, from the
            // options in the installed unit.
            let sign = |installed: &Installed| sign(context, kind, installed, prepare);
            context.find(kind, suffix).and_then(|service| match verb {
                Verb::Start => ops::start(context, service, kind, &sign, out),
                Verb::Stop => ops::stop(context, service, kind, out),
                Verb::Restart => ops::restart(context, service, kind, &sign, out),
                Verb::Logs => ops::logs(
                    context,
                    service,
                    kind,
                    request.lines,
                    request.follow,
                    &|| true,
                    out,
                ),
                Verb::Remove => {
                    ops::remove(context, service, kind, request.force, request.log, out)
                }
                _ => unreachable!("handled above"),
            })
        }
    };
    match result {
        Ok(()) => exit::OK,
        Err(message) => {
            let _ = writeln!(err, "{message}");
            exit::FAILED
        }
    }
}

/// The options a unit's arguments were installed from: without the program's command words
/// (`serve`, `hub serve`, `worker run`) and the log option `install` adds.
pub fn own_options(kind: Kind, arguments: &[String]) -> Vec<String> {
    let commands: &[&[&str]] = match kind {
        Kind::Hub => &[&["hub", "serve"], &["serve"]],
        Kind::Mac => &[&["serve"]],
        Kind::Workers => &[&["worker", "run"]],
    };
    let skip = commands
        .iter()
        .find(|words| {
            arguments.len() >= words.len() && words.iter().zip(arguments).all(|(a, b)| *a == b)
        })
        .map_or(0, |words| words.len());
    let mut options = Vec::new();
    let mut rest = arguments[skip..].iter();
    while let Some(word) = rest.next() {
        if word == ops::LOG_FILE_OPTION {
            rest.next();
        } else if !word.starts_with(&format!("{}=", ops::LOG_FILE_OPTION)) {
            options.push(word.clone());
        }
    }
    options
}

/// The installed services of `kind` whose unit runs with `option`.
fn installed_with(context: &Context, kind: Kind, option: &str) -> Vec<Service> {
    context
        .installed(kind)
        .into_iter()
        .filter(|service| {
            files::read_own(&context.unit_path(service), 256 * 1024)
                .ok()
                .flatten()
                .and_then(|text| unit::parse(context.platform, &text))
                .is_some_and(|installed| installed.arguments.iter().any(|word| word == option))
        })
        .collect()
}

/// A Mac's devices are offered once: by a `mac` service, or by a hub that joined this Mac,
/// never both.
fn refuse_two_macs(context: &Context, kind: Kind, options: &[String]) -> Result<(), Problem> {
    match kind {
        Kind::Mac if !installed_with(context, Kind::Hub, "--join").is_empty() => {
            Err(Problem::Failed(format!(
                "The hub service on this Mac runs with --join, so it offers this Mac's devices already. A mac service beside it would offer them twice: remove that hub service ({} remove hub) or install it again without --join first.",
                context.command
            )))
        }
        Kind::Hub
            if options.iter().any(|word| word == "--join")
                && !context.installed(Kind::Mac).is_empty() =>
        {
            Err(Problem::Failed(format!(
                "A mac service is installed on this Mac and offers its devices already; a hub with --join would offer them twice. Remove it first ({} remove mac), or install the hub without --join.",
                context.command
            )))
        }
        _ => Ok(()),
    }
}

fn state_suffix(context: &Context, kind: Kind, folder: &str) -> Option<String> {
    let folder = files::absolute(folder, &context.home.home, &current_folder());
    let default = match kind {
        Kind::Hub => Some(context.home.default_hub_state()),
        Kind::Mac => Some(context.home.default_mac_state()),
        Kind::Workers => None,
    };
    suffix_for(&folder, default.as_deref())
}

fn current_folder() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

fn install_or_print(
    context: &Context,
    request: &Request,
    prepare: &Prepare,
    names: &[String],
    variable: &dyn Fn(&str) -> Option<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), Problem> {
    let kind = request.kinds[0];
    if request.system && kind == Kind::Mac {
        return Err(Problem::Usage(
            "print --system shows a system unit for the hub or the workers of a Linux machine only."
                .into(),
        ));
    }
    if request.verb == Verb::Install {
        refuse_two_macs(context, kind, &request.options)?;
    }
    let situation = Situation {
        print_only: request.verb == Verb::Print,
        system: request.system,
        running: if request.verb == Verb::Install {
            running(context, kind)
        } else {
            Vec::new()
        },
        installed_program: None,
        environment: None,
    };
    let mut prepared = prepare(kind, &request.options, &situation)?;
    let environment = environment::for_unit(kind, names, variable, &current_folder())?;
    if request.system && kind == Kind::Workers {
        // As for the hub below: nothing outside the unit's folder can be written, and a home
        // folder cannot even be read.
        let file = prepared
            .arguments
            .iter()
            .find(|word| word.starts_with('/'))
            .map(Path::new);
        if file.is_none_or(|file| !file.starts_with(unit::SYSTEM_WORKERS_DIR)) {
            return Err(Problem::Usage(format!(
                "A system unit for workers keeps everything in {0}, the only folder it may write. Name the workers file there, for example {0}/workers.json.",
                unit::SYSTEM_WORKERS_DIR
            )));
        }
        let text = unit::render_system_workers(
            &prepared.program.to_string_lossy(),
            &prepared.arguments,
            &environment.kept,
        )?;
        return out
            .write_all(text.as_bytes())
            .map_err(|error| Problem::Failed(error.to_string()));
    }
    if request.system {
        // The system unit gives the hub /var/lib/tether-hub and makes every other folder
        // read-only (ProtectSystem=strict), so another state folder could never be written.
        if let Some(folder) = option(&prepared.arguments, "--state-dir")
            && Path::new(folder) != Path::new(unit::SYSTEM_STATE_DIR)
        {
            return Err(Problem::Usage(format!(
                "A system unit keeps the hub's state in {}, the only folder it may write; leave out --state-dir {folder}.",
                unit::SYSTEM_STATE_DIR
            )));
        }
        let text = unit::render_system(
            &prepared.program.to_string_lossy(),
            &prepared.arguments,
            &environment.kept,
        )?;
        return out
            .write_all(text.as_bytes())
            .map_err(|error| Problem::Failed(error.to_string()));
    }
    let suffix = prepared.state.as_deref().and_then(|state| {
        suffix_for(
            &current_folder().join(state),
            prepared.default_state.as_deref(),
        )
    });
    if moves_on_upgrade(&prepared.program) {
        prepared.notes.push(format!(
            "It runs {}, which the next upgrade removes. Put the folder of its link on your PATH and install it again from there.",
            prepared.program.display()
        ));
    }
    let mut ready = prepared.ready;
    let mut occupied = prepared.occupied;
    let install = Install {
        service: Service::new(kind, suffix),
        program: prepared.program,
        arguments: prepared.arguments,
        environment,
        what: prepared.what,
        ready: &mut *ready,
        force: request.force,
        notes: prepared.notes,
        goal: prepared.goal,
        started_by: prepared.started_by,
        occupied: &mut *occupied,
    };
    if request.verb == Verb::Print {
        let (path, text) = ops::planned(context, &install)?;
        // The unit alone on stdout, so it can be saved and loaded as it is.
        return out
            .write_all(text.as_bytes())
            .and_then(|()| writeln!(err, "install would write this to {}", path.display()))
            .map_err(|error| Problem::Failed(error.to_string()));
    }
    Ok(ops::install(context, install, out)?)
}

/// The path to put in a unit for the running program: the entry on `PATH` that leads to it
/// (`/opt/homebrew/bin/tether`, which an upgrade keeps), else the program's own path.
pub fn stable_program(current: &Path, path: Option<&str>) -> PathBuf {
    let Ok(resolved) = current.canonicalize() else {
        return current.to_path_buf();
    };
    let Some(name) = current.file_name() else {
        return current.to_path_buf();
    };
    path.unwrap_or_default()
        .split(':')
        .filter(|folder| folder.starts_with('/'))
        .map(|folder| Path::new(folder).join(name))
        .find(|candidate| {
            candidate
                .canonicalize()
                .is_ok_and(|found| found == resolved)
        })
        .unwrap_or_else(|| current.to_path_buf())
}

/// Whether a program path changes with the next upgrade: one inside a versioned package
/// folder, such as Homebrew's `Cellar/tether/0.7.0/bin/tether`.
pub fn moves_on_upgrade(program: &Path) -> bool {
    let text = program.to_string_lossy();
    text.contains("/Cellar/") || text.contains("/nix/store/") || text.contains("/Caskroom/")
}

/// The options with every path option made absolute, `~/` expanded, so the unit does not
/// depend on the folder it was installed from.
pub fn absolute_options(options: &[String], path_options: &[&str], home: &Path) -> Vec<String> {
    let current = current_folder();
    let absolute = |value: &str| {
        files::absolute(value, home, &current)
            .to_string_lossy()
            .into_owned()
    };
    let mut result = Vec::with_capacity(options.len());
    let mut words = options.iter();
    while let Some(word) = words.next() {
        if let Some((flag, value)) = word.split_once('=')
            && path_options.contains(&flag)
        {
            result.push(format!("{flag}={}", absolute(value)));
        } else if path_options.contains(&word.as_str()) {
            result.push(word.clone());
            if let Some(value) = words.next() {
                result.push(absolute(value));
            }
        } else {
            result.push(word.clone());
        }
    }
    result
}

/// The value of `--name value` or `--name=value` in `options`; the last one wins.
pub fn option<'a>(options: &'a [String], name: &str) -> Option<&'a str> {
    let mut found = None;
    let mut words = options.iter();
    while let Some(word) = words.next() {
        if word == name {
            found = words.next().map(String::as_str);
        } else if let Some(value) = word
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('='))
        {
            found = Some(value);
        }
    }
    found
}

/// Refuses an option a unit must not carry, naming what to use instead.
pub fn refuse_options(options: &[String], refused: &[(&str, &str)]) -> Result<(), String> {
    for word in options {
        let flag = word.split_once('=').map_or(word.as_str(), |(flag, _)| flag);
        if let Some((_, instead)) = refused.iter().find(|(name, _)| *name == flag) {
            return Err(format!("A service cannot run with {flag}: {instead}"));
        }
    }
    Ok(())
}

/// Checks that a token file is a private regular file of this user.
pub fn check_private_file(path: &Path, what: &str) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{what} {}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{what} {} is not a regular file.", path.display()));
    }
    match files::inspect(path, false) {
        None => Ok(()),
        Some(problem) => Err(format!(
            "{what} {} {problem}. Fix it with chmod 600 {} (or tether-fleet doctor --fix).",
            path.display(),
            path.display()
        )),
    }
}

/// The usage text, for a program that names itself `program` (`tether service`).
pub fn usage(program: &str, only: Option<Kind>) -> String {
    let kind = match only {
        Some(_) => String::new(),
        None => " hub|mac|workers".into(),
    };
    let status_kind = match only {
        Some(_) => String::new(),
        None => " [hub|mac|workers]".into(),
    };
    let (options, example) = match only {
        Some(Kind::Workers) => (
            "The service runs tether-fleet worker run: name its workers file.",
            " ~/fleet/workers.json",
        ),
        Some(_) => (
            "The options of the service are those of serve.",
            " --listen 0.0.0.0:48640 --state-dir ~/fleet-hub",
        ),
        None => (
            "The options of the service are those of the command it runs: tether hub serve for hub,\n\
             tether serve for mac. workers takes the workers file of tether-fleet worker run.",
            " hub --listen 0.0.0.0:48640 --state-dir ~/fleet-hub",
        ),
    };
    let what = match only {
        Some(Kind::Workers) => "the disposable workers of this machine",
        _ => "the fleet hub, this Mac or its workers",
    };
    format!(
        "Usage:\n  {program} install{kind} [--force] [options of the service]\n  {program} status{status_kind} [--json]\n  {program} start|stop|restart{kind} [--state-dir <path>]\n  {program} logs{kind} [--lines <n>] [--follow] [--state-dir <path>]\n  {program} print{kind} [--system] [options of the service]\n  {program} remove{kind} [--log] [--force] [--state-dir <path>]\n\n\
         Runs {what} as a service of the logged-in user (a\n\
         LaunchAgent on macOS, a systemd user unit on Linux), started at login and again 10 seconds\n\
         after a crash. install checks the options, starts the service and waits up to 20 seconds\n\
         for its answer; when it does not come up, nothing stays installed. print shows the unit\n\
         and changes nothing. remove never deletes state.\n\n\
         {options}\n\n\
         Example:\n  {program} install{example}\n  {program} status --json\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn reads_the_verbs_kinds_and_options() {
        let request = parse(
            &words("install hub --force --listen 0.0.0.0:48640 --state-dir /srv/hub"),
            None,
        )
        .unwrap();
        assert_eq!(request.verb, Verb::Install);
        assert_eq!(request.kinds, [Kind::Hub]);
        assert!(request.force);
        assert_eq!(
            request.options,
            words("--listen 0.0.0.0:48640 --state-dir /srv/hub")
        );
        assert_eq!(request.state_dir.as_deref(), Some("/srv/hub"));
        let request = parse(&words("status --json"), None).unwrap();
        assert_eq!(request.kinds, Kind::ALL);
        assert!(request.json);
        let request = parse(&words("logs mac -n 5 --follow"), None).unwrap();
        assert_eq!((request.lines, request.follow), (5, true));
        let request = parse(&words("remove --log"), Some(Kind::Hub)).unwrap();
        assert_eq!(request.kinds, [Kind::Hub]);
        assert!(request.log);
        assert!(
            parse(&words("stop mac --listen 1"), None)
                .unwrap_err()
                .contains("takes no option --listen")
        );
        assert!(
            parse(&words("start"), None)
                .unwrap_err()
                .contains("Name the service")
        );
        assert!(
            parse(&words("start fridge"), None)
                .unwrap_err()
                .contains("Unknown service")
        );
        assert!(parse(&words("logs hub --lines 0"), None).is_err());
        assert!(
            parse(&words("print hub --json"), None)
                .unwrap()
                .options
                .contains(&"--json".to_owned())
        );
    }

    #[test]
    fn a_program_of_one_kind_takes_its_name_once_and_status_no_state_folder() {
        let request = parse(&words("install hub --listen 127.0.0.1:1"), Some(Kind::Hub)).unwrap();
        assert_eq!(request.kinds, [Kind::Hub]);
        assert_eq!(request.options, words("--listen 127.0.0.1:1"));
        let request = parse(&words("print hub --system"), Some(Kind::Hub)).unwrap();
        assert!(request.system && request.options.is_empty());
        // Only right after the verb: elsewhere it is an option of the program, for it to refuse.
        let request = parse(&words("install --listen 127.0.0.1:1 hub"), Some(Kind::Hub)).unwrap();
        assert_eq!(request.options.last().map(String::as_str), Some("hub"));
        // `status` reports every service of a kind; a state folder there would be ignored.
        assert!(
            parse(&words("status --state-dir /srv/hub"), None)
                .unwrap_err()
                .contains("takes no option --state-dir")
        );
        assert_eq!(parse(&words("logs hub"), None).unwrap().lines, 50);
    }

    /// Every `tether service …`, `tether hub service …` and `tether-hub service …` command in the
    /// guides parses, and no kind word ends up among the program's options.
    #[test]
    fn every_service_command_in_the_guides_parses() {
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs");
        let programs = [
            ("tether service ", None),
            ("tether hub service ", Some(Kind::Hub)),
            ("tether-hub service ", Some(Kind::Hub)),
            ("tether-fleet service ", Some(Kind::Workers)),
        ];
        let mut seen = 0;
        for entry in std::fs::read_dir(&docs).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "md") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                for (program, only) in programs {
                    let mut rest = line;
                    while let Some(at) = rest.find(program) {
                        let after = &rest[at + program.len()..];
                        rest = after;
                        let command = after
                            .split(['`', '|', '#', ';', '"'])
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .trim_end_matches('\\')
                            .replace("<kind>", "hub");
                        let words: Vec<String> =
                            command.split_whitespace().map(str::to_owned).collect();
                        // A command named in prose (“tether service install writes…”) is not
                        // one to run: a verb alone, or a word that is no verb.
                        if words.len() < 2 || Verb::parse(&words[0]).is_none() {
                            continue;
                        }
                        let request = parse(&words, only).unwrap_or_else(|error| {
                            panic!("{}: “{program}{command}”: {error}", path.display())
                        });
                        for kind in Kind::ALL {
                            assert!(
                                !request.options.iter().any(|option| option == kind.word()),
                                "{}: “{program}{command}” passes {} to the program",
                                path.display(),
                                kind.word()
                            );
                        }
                        seen += 1;
                    }
                }
            }
        }
        assert!(
            seen >= 10,
            "found only {seen} service commands in the guides"
        );
    }

    /// Wrong options exit 2 like any wrong command line; a machine that stands in the way exits 1.
    /// A system unit may keep its state only in the folder it is allowed to write.
    #[test]
    fn usage_problems_exit_two_and_a_system_unit_keeps_its_state_folder() {
        let folder = tempfile::tempdir().unwrap();
        let fake = crate::manager::fake::Fake::new();
        let context = Context {
            platform: Platform::Launchd,
            home: Home {
                home: folder.path().to_path_buf(),
                config_home: None,
                state_home: None,
            },
            identity: Identity::release(),
            system: &fake,
            user: "someone".into(),
            command: "tether-hub service".into(),
        };
        let run = |request: &str, prepare: &Prepare| {
            let request = parse(&words(request), None).unwrap();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let status = run_in(
                &context,
                &request,
                prepare,
                &[],
                &|_| None,
                &mut out,
                &mut err,
            );
            let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
            (status, text(out), text(err))
        };
        let usage = |_: Kind, _: &[String], _: &Situation| -> Result<Prepared<'static>, Problem> {
            Err(Problem::Usage("Unknown option --x.".into()))
        };
        let failed = |_: Kind, _: &[String], _: &Situation| -> Result<Prepared<'static>, Problem> {
            Err(Problem::Failed("The socket is in use.".into()))
        };
        let (status, _, err) = run("install hub --x", &usage);
        assert_eq!(
            (status, err.as_str()),
            (exit::USAGE, "Unknown option --x.\n")
        );
        assert_eq!(run("install hub --x", &failed).0, exit::FAILED);
        assert_eq!(run("print mac --system", &usage).0, exit::USAGE);

        let hub = |_: Kind,
                   options: &[String],
                   situation: &Situation|
         -> Result<Prepared<'static>, Problem> {
            assert!(situation.system && situation.print_only);
            let mut arguments = vec!["serve".to_owned()];
            arguments.extend(options.iter().cloned());
            Ok(Prepared {
                program: "/usr/local/bin/tether-hub".into(),
                arguments,
                what: "the hub".into(),
                ready: Box::new(|| Ok(())),
                notes: Vec::new(),
                state: None,
                default_state: None,
                goal: None,
                started_by: None,
                occupied: Box::new(|| None),
            })
        };
        let (status, out, err) = run("print hub --system --state-dir /srv/hub", &hub);
        assert_eq!(status, exit::USAGE);
        assert!(out.is_empty());
        assert!(err.contains(unit::SYSTEM_STATE_DIR), "{err}");
        let (status, out, _) = run("print hub --system", &hub);
        assert_eq!(status, exit::OK);
        assert!(out.contains("ProtectSystem=strict"), "{out}");
        let given = format!("print hub --system --state-dir {}", unit::SYSTEM_STATE_DIR);
        assert_eq!(run(&given, &hub).0, exit::OK);

        let workers = |_: Kind,
                       options: &[String],
                       situation: &Situation|
         -> Result<Prepared<'static>, Problem> {
            let (file, rest) = crate::workers::file(options, Path::new("/"), "install")?;
            crate::workers::prepared("/usr/bin/tether-fleet".into(), &file, rest, situation)
        };
        let (status, out, err) = run("print workers --system /srv/workers.json", &workers);
        assert_eq!(status, exit::USAGE);
        assert!(out.is_empty());
        assert!(err.contains(unit::SYSTEM_WORKERS_DIR), "{err}");
        let given = format!(
            "print workers --system {}/workers.json",
            unit::SYSTEM_WORKERS_DIR
        );
        let (status, out, _) = run(&given, &workers);
        assert_eq!(status, exit::OK);
        assert!(out.contains("DeviceAllow=/dev/kvm rw\n"), "{out}");
    }

    #[test]
    fn the_usage_of_a_program_with_one_kind_names_no_other() {
        let workers = usage("tether-fleet service", Some(Kind::Workers));
        assert!(workers.contains("tether-fleet service install ~/fleet/workers.json\n"));
        assert!(!workers.contains("--listen") && !workers.contains("the fleet hub"));
        let every = usage("tether service", None);
        assert!(every.contains("tether service install hub --listen 0.0.0.0:48640"));
    }

    /// `start` and `restart` check the service with the environment in its unit, not with the
    /// shell's, and tell the program which processes are its own. `print` writes the unit alone
    /// to stdout, so it can be saved and loaded.
    #[test]
    fn an_installed_service_is_checked_with_its_own_environment() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("Cellar/tether/1.0/bin/tether-hub");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        let fake = crate::manager::fake::Fake::new();
        let context = Context {
            platform: Platform::Launchd,
            home: Home {
                home: folder.path().join("home"),
                config_home: None,
                state_home: None,
            },
            identity: Identity::release(),
            system: &fake,
            user: "someone".into(),
            command: "tether-hub service".into(),
        };
        let seen = std::cell::RefCell::new(Vec::new());
        let prepare = |_: Kind,
                       options: &[String],
                       situation: &Situation|
         -> Result<Prepared<'static>, Problem> {
            let shell = |_: &str| Some("the shell's".to_owned());
            seen.borrow_mut().push((
                situation.variable("TETHER_HUB_LISTEN", &shell),
                situation.variable("TETHER_HUB_HTTPS", &shell),
                situation.variable("HOME", &shell),
                situation.running.len(),
            ));
            let mut arguments = vec!["serve".to_owned()];
            arguments.extend(options.iter().cloned());
            Ok(Prepared {
                program: program.clone(),
                arguments,
                what: "the hub".into(),
                ready: Box::new(|| Ok(())),
                notes: Vec::new(),
                state: None,
                default_state: None,
                goal: None,
                started_by: None,
                occupied: Box::new(|| None),
            })
        };
        let installing =
            |name: &str| (name == "TETHER_HUB_LISTEN").then(|| "127.0.0.1:1".to_owned());
        let run = |request: &str| {
            let request = parse(&words(request), None).unwrap();
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let status = run_in(
                &context,
                &request,
                &prepare,
                &[],
                &installing,
                &mut out,
                &mut err,
            );
            let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
            (status, text(out), text(err))
        };
        let (status, out, err) = run("print hub");
        assert_eq!(status, exit::OK);
        assert!(out.starts_with("<?xml"), "{out}");
        assert!(err.contains("LaunchAgents"), "{err}");
        let (status, out, err) = run("install hub");
        assert_eq!(status, exit::OK, "{err}");
        assert!(out.contains("which the next upgrade removes"), "{out}");
        seen.borrow_mut().clear();
        let shells = || Some("the shell's".to_owned());
        for (verb, running) in [("restart hub", 1), ("stop hub", 0), ("start hub", 0)] {
            let (status, _, err) = run(verb);
            assert_eq!(status, exit::OK, "{err}");
            if verb != "stop hub" {
                assert_eq!(
                    seen.borrow_mut().pop().unwrap(),
                    (Some("127.0.0.1:1".to_owned()), None, shells(), running)
                );
            }
        }
    }

    #[test]
    fn a_units_options_are_what_it_was_installed_with() {
        let options = |kind, text: &str| own_options(kind, &words(text));
        assert_eq!(
            options(
                Kind::Hub,
                "hub serve --listen 127.0.0.1:1 --log-file /Users/someone/hub.log"
            ),
            words("--listen 127.0.0.1:1")
        );
        assert_eq!(
            options(Kind::Hub, "serve --log-file=/x.log --state-dir /srv/hub"),
            words("--state-dir /srv/hub")
        );
        assert_eq!(
            options(
                Kind::Mac,
                "serve --hub https://fleet.example.com --detached"
            ),
            words("--hub https://fleet.example.com --detached")
        );
        assert_eq!(
            options(Kind::Workers, "worker run /Users/someone/workers.json"),
            words("/Users/someone/workers.json")
        );
    }

    /// A Mac's devices are offered once: a mac service and a hub that joined this Mac exclude
    /// each other.
    #[test]
    fn a_mac_service_and_a_joined_hub_exclude_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let fake = crate::manager::fake::Fake::new();
        let context = Context {
            platform: Platform::Launchd,
            home: Home {
                home: folder.path().to_path_buf(),
                config_home: None,
                state_home: None,
            },
            identity: Identity::release(),
            system: &fake,
            user: "someone".into(),
            command: "tether service".into(),
        };
        let write = |kind: Kind, arguments: &str| {
            let service = Service::new(kind, None);
            let unit = unit::Unit {
                label: context.id(&service),
                kind,
                program: "/usr/local/bin/tether".into(),
                arguments: words(arguments),
                environment: Vec::new(),
                working_directory: folder.path().to_path_buf(),
            };
            let path = context.unit_path(&service);
            files::private_folder(path.parent().unwrap()).unwrap();
            files::write_private(&path, &unit::render(context.platform, &unit).unwrap()).unwrap();
        };
        assert!(refuse_two_macs(&context, Kind::Mac, &[]).is_ok());
        write(Kind::Hub, "hub serve --listen 127.0.0.1:1");
        assert!(refuse_two_macs(&context, Kind::Mac, &[]).is_ok());
        write(Kind::Hub, "hub serve --join --detached");
        let problem = refuse_two_macs(&context, Kind::Mac, &[]).unwrap_err();
        assert!(
            problem.message().contains("tether service remove hub"),
            "{problem:?}"
        );
        std::fs::remove_file(context.unit_path(&Service::new(Kind::Hub, None))).unwrap();
        write(Kind::Mac, "serve --hub https://fleet.example.com");
        assert!(refuse_two_macs(&context, Kind::Hub, &words("--listen 127.0.0.1:1")).is_ok());
        let problem = refuse_two_macs(&context, Kind::Hub, &words("--join")).unwrap_err();
        assert!(problem.message().contains("remove mac"), "{problem:?}");
    }

    #[test]
    fn path_options_become_absolute_and_keep_every_character() {
        let home = Path::new("/Users/someone");
        let options = words("--state-dir ~/hub --web-root=~/a%20$b --listen 0.0.0.0:1");
        let absolute = absolute_options(&options, &["--state-dir", "--web-root"], home);
        assert_eq!(absolute[1], "/Users/someone/hub");
        assert_eq!(absolute[2], "--web-root=/Users/someone/a%20$b");
        assert_eq!(&absolute[3..], &options[3..]);
        assert_eq!(option(&options, "--web-root"), Some("~/a%20$b"));
        assert_eq!(option(&options, "--listen"), Some("0.0.0.0:1"));
    }

    #[test]
    fn finds_the_stable_path_of_a_linked_program() {
        let folder = tempfile::tempdir().unwrap();
        let cellar = folder.path().join("Cellar/tether/1.0/bin");
        std::fs::create_dir_all(&cellar).unwrap();
        let real = cellar.join("tether");
        std::fs::write(&real, "").unwrap();
        let bin = folder.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(&real, bin.join("tether")).unwrap();
        let path = format!("relative:/nowhere:{}", bin.display());
        assert_eq!(stable_program(&real, Some(&path)), bin.join("tether"));
        assert_eq!(stable_program(&real, Some("/nowhere")), real);
        assert!(moves_on_upgrade(&real));
        assert!(!moves_on_upgrade(&bin.join("tether")));
    }

    #[test]
    fn refuses_options_that_need_a_secret_and_loose_token_files() {
        let refused = [("--http-port", "it needs a token in its arguments.")];
        assert!(
            refuse_options(&words("--http-port=80"), &refused)
                .unwrap_err()
                .contains("--http-port")
        );
        assert!(refuse_options(&words("--listen 1"), &refused).is_ok());
        let folder = tempfile::tempdir().unwrap();
        let token = folder.path().join("token");
        std::fs::write(&token, "x").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(check_private_file(&token, "The token file").is_err());
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        check_private_file(&token, "The token file").unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&token, &link).unwrap();
        assert!(
            check_private_file(&link, "The token file")
                .unwrap_err()
                .contains("not a regular file")
        );
    }
}
