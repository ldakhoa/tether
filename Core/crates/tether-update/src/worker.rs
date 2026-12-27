//! Going through an update, stage by stage. Each stage is written to `state.json` before it
//! begins and can be begun again, so the process may be killed at any point: the next one goes
//! on, and where it cannot, the services go back to the version from before.

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tether_service::manager::belongs_to;
use tether_service::ops::{self, Context, Goal, Sign, State as Stands};
use tether_service::unit::Installed;
use tether_service::{Kind, Service, files, log};

use crate::package::{INSTALL_LIMIT, Method, Package, Tools};
use crate::state::{Folder, LinkNote, Managed, State, now};
use crate::{Noted, Outcome, Progress, Reason, Stage, Version, copy, supervised};

const POLL: Duration = Duration::from_secs(1);

/// The supervisor's count (missing when it has no current status) and the worker processes
/// that reported. A replacement worker needs time to hear from the hub in its own right.
#[derive(Default, PartialEq, Eq)]
struct Workers {
    supervisors: Vec<(u32, Option<usize>)>,
    links: Vec<u32>,
}

/// How a service tells that it is up; the program that runs the update builds it from the
/// installed unit.
pub type SignOf<'a> = dyn Fn(Kind, &Installed) -> Result<Sign<'static>, String> + 'a;

/// How long an update waits.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For agents to finish with their devices.
    pub holds: Duration,
    /// For a hub link to say that the hub keeps the Mac's devices back.
    pub pause: Duration,
    /// For the new version to answer, and as long again for its hub to take it.
    pub answer: Duration,
    /// For a service to have kept running before it counts as up.
    pub steady: Duration,
    /// For a new worker of each target to be connected to the hub. Devices start one at a time,
    /// and each may take minutes.
    pub workers: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            holds: Duration::from_secs(60 * 60),
            pause: Duration::from_secs(60),
            answer: Duration::from_secs(120),
            steady: Duration::from_secs(5),
            workers: Duration::from_secs(20 * 60),
        }
    }
}

/// The machine an update works on.
pub struct Machine<'a> {
    pub context: &'a Context<'a>,
    pub folder: &'a Folder,
    pub variable: &'a dyn Fn(&str) -> Option<String>,
    pub sign: &'a SignOf<'a>,
    /// Whether all of this runs in a container, whose image is what gets replaced.
    pub in_container: bool,
    pub limits: Limits,
}

/// What a person or a hub asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ask {
    /// None is the newest one.
    pub version: Option<Version>,
    pub now: bool,
    pub backup: Option<PathBuf>,
    /// The id a hub gave its request.
    pub by_hub: Option<String>,
}

/// A reason, and what this machine knows about it.
pub type Failure = (Reason, Option<String>);

/// Where the worker stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Finished,
    /// The copy is complete: a worker started from it goes on, because the installation is
    /// about to replace the program this one runs from.
    FromCopy,
}

fn plain(reason: Reason) -> Failure {
    (reason, None)
}

fn told(reason: Reason) -> impl Fn(String) -> Failure {
    move |why| (reason, Some(why))
}

impl Machine<'_> {
    /// The installation `program` belongs to. One that runs from the copy, after an update that
    /// went back, belongs to the package that was updated.
    pub fn package(&self, program: &Path) -> Result<Package, Reason> {
        if self.in_container {
            return Err(Reason::Container);
        }
        let path = (self.variable)("PATH");
        if copy::version_of(self.folder, program).is_some() {
            let state = self.folder.state().map_err(|_| Reason::StateUnusable)?;
            return state
                .ok_or(Reason::UnknownInstall)?
                .package
                .again(&self.context.home.home, path.as_deref());
        }
        if self.context.platform == tether_service::Platform::Systemd
            && program.ends_with("tether-fleet")
        {
            return Package::linux(program, &self.context.home.home);
        }
        Package::find(program, path.as_deref())
    }

    /// The services that run from `package`, each with what is installed for it.
    pub fn services(&self, package: &Package) -> Vec<(ops::Entry, Installed)> {
        [Kind::Mac, Kind::Hub, Kind::Workers]
            .into_iter()
            .filter(|kind| package.method != Method::Linux || *kind == Kind::Workers)
            .flat_map(|kind| self.context.installed(kind))
            .filter_map(|service| {
                let entry = ops::entry(self.context, &service);
                let installed = entry.installed.clone()?;
                (package.holds(&installed.program)
                    || copy::version_of(self.folder, &installed.program).is_some())
                .then_some((entry, installed))
            })
            .collect()
    }

    /// The version a program on disk says it is.
    pub fn version_at(&self, program: &Path) -> Option<Version> {
        let ran = self
            .context
            .system
            .run(&program.to_string_lossy(), &["--version".to_owned()]);
        let line = ran.stdout.lines().next()?;
        ran.success
            .then(|| Version::parse(line.split_whitespace().last()?))
            .flatten()
    }

    /// Checks what can be checked at once and says what the update would do. Nothing is
    /// written.
    pub fn plan(&self, program: &Path, ask: &Ask, id: String) -> Result<State, Failure> {
        let package = self.package(program).map_err(plain)?;
        let found = self.services(&package);
        if found.is_empty() {
            return Err(plain(Reason::NoService));
        }
        let hub = found
            .iter()
            .any(|(entry, _)| entry.service.kind == Kind::Hub);
        if hub && ask.by_hub.is_some() {
            return Err(plain(Reason::HubHere));
        }
        let copied = found
            .iter()
            .find_map(|(_, installed)| copy::version_of(self.folder, &installed.program));
        let from = copied
            .or_else(|| self.version_at(&package.program(package.updater())))
            .ok_or_else(|| plain(Reason::UnknownInstall))?;
        let mut services = Vec::new();
        let mut allowed = false;
        for (entry, installed) in &found {
            let name = entry.service.kind.word();
            if entry.edited {
                return Err((
                    Reason::UnitEdited,
                    Some(format!("It is the {name} service.")),
                ));
            }
            let on = match &entry.state {
                Stands::Running => true,
                Stands::Stopped if entry.last_exit.is_none() => false,
                _ => {
                    return Err((
                        Reason::ServiceDown,
                        Some(format!("It is the {name} service.")),
                    ));
                }
            };
            if package.method == Method::Linux {
                if installed
                    .program
                    .file_name()
                    .is_none_or(|name| name != package.updater())
                {
                    return Err(plain(Reason::UnknownInstall));
                }
                let updates = supervised::linux_updates(installed)
                    .ok_or_else(|| plain(Reason::UnknownInstall))?;
                allowed |= on && updates;
            }
            let runs = entry.running_version.as_deref().and_then(Version::parse);
            if on && runs.is_some_and(|runs| runs != from) {
                return Err((
                    Reason::RestartDue,
                    Some(format!(
                        "The {name} service runs {} and {from} is installed. Run {} restart {name}.",
                        runs.map_or_else(String::new, |runs| runs.to_string()),
                        self.context.command
                    )),
                ));
            }
            let program = installed
                .program
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("tether")
                .to_owned();
            services.push(Managed::new(&entry.service, program, on));
        }
        // The supervisor already checked. Read the current file too, including when
        // somebody withdrew permission while a request waited for the update lock.
        if package.method == Method::Linux && ask.by_hub.is_some() && !allowed {
            return Err(plain(Reason::UpdatedByItsMachine));
        }
        let is_current = ask.version == Some(from);
        if ask.version.is_some_and(|version| version < from) {
            return Err(plain(Reason::OlderVersion));
        }
        if hub && !is_current && ask.backup.is_none() {
            return Err(plain(Reason::BackupNeeded));
        }
        let progress = Progress {
            id,
            by_hub: ask.by_hub.is_some(),
            from,
            to: ask.version,
            stage: Stage::Checking,
            outcome: None,
            failed_at: None,
            reason: None,
            down: false,
            started_at: now(),
            finished_at: None,
            noted: false,
        };
        let mut state = State::new(progress, package, services);
        state.now = ask.now;
        state.backup.clone_from(&ask.backup);
        Ok(state)
    }

    /// Goes on with `state` until it is finished or the copy has to take over.
    pub fn run(&self, state: &mut State) -> Next {
        state.worker = Some(std::process::id());
        loop {
            if state.finished() {
                state.package.discard_staged(self.folder);
                self.save(state);
                return Next::Finished;
            }
            state.tries += 1;
            if !self.save(state) && state.progress.stage != Stage::Returning {
                // Whoever comes after a crash would not know where this one was.
                let why = "Could not write what the update does.".to_owned();
                self.give_up(state, (Reason::StateUnusable, Some(why)));
                continue;
            }
            let copied = state.copy.is_some();
            let step = match state.progress.stage {
                Stage::Checking => self.check(state),
                Stage::Copying => self.copy(state),
                Stage::Waiting => self.wait(state),
                Stage::Installing => self.install(state),
                Stage::Restarting => self.restart(state),
                Stage::Returning => {
                    self.go_back(state);
                    Ok(())
                }
                Stage::Unknown => Err(plain(Reason::StateUnusable)),
            };
            if let Err(failure) = step {
                self.give_up(state, failure);
            } else if !copied && state.copy.is_some() {
                self.save(state);
                return Next::FromCopy;
            }
        }
    }

    fn save(&self, state: &mut State) -> bool {
        self.folder.write_state(state).is_ok()
    }

    /// Before anything was changed there is nothing to go back from.
    fn give_up(&self, state: &mut State, (reason, detail): Failure) {
        let untouched = matches!(state.progress.stage, Stage::Checking | Stage::Copying);
        state.failed(reason, detail);
        if untouched {
            state.finish(Outcome::Failed);
        } else {
            state.go(Stage::Returning);
        }
    }

    fn check(&self, state: &mut State) -> Result<(), Failure> {
        let from = state.progress.from;
        let to = match state.progress.to {
            Some(version) if version == from => version,
            asked => {
                let lock = self.installer_lock(Duration::ZERO)?;
                let mut tools = Tools {
                    folder: self.folder,
                    variable: self.variable,
                    lock: &lock,
                    output: self.folder.fresh_output(),
                };
                match asked {
                    Some(version) => {
                        state.package.offers(version, &mut tools).map_err(plain)?;
                        version
                    }
                    None => {
                        let newest = state.package.newest(&mut tools).map_err(plain)?;
                        if state.package.method == Method::Linux && newest > from {
                            state.package.offers(newest, &mut tools).map_err(plain)?;
                        }
                        let _ = self.folder.write_newest(newest);
                        newest
                    }
                }
            }
        };
        state.progress.to = Some(to);
        if to < from {
            return Err(plain(Reason::OlderVersion));
        }
        if to == from {
            state.finish(Outcome::Current);
        } else {
            self.check_backup(state)?;
            state.go(Stage::Copying);
        }
        Ok(())
    }

    /// A hub is stopped before its state is copied. What would keep the copy from being made is
    /// said while it still runs.
    fn check_backup(&self, state: &State) -> Result<(), Failure> {
        let hubs = state
            .services
            .iter()
            .filter(|managed| managed.on)
            .filter_map(Managed::service)
            .filter(|service| service.kind == Kind::Hub);
        for service in hubs {
            let folder = state
                .backup
                .as_deref()
                .ok_or_else(|| plain(Reason::BackupNeeded))?;
            let installed =
                ops::unchanged(self.context, &service).map_err(told(Reason::UnitEdited))?;
            copy::can_back_up(&self.hub_state(&installed), folder)
                .map_err(told(Reason::BackupFailed))?;
        }
        Ok(())
    }

    fn installer_lock(&self, within: Duration) -> Result<std::fs::File, Failure> {
        self.folder
            .installer_lock(within, &|time| self.context.system.sleep(time))
            .map_err(told(Reason::StateUnusable))?
            .ok_or_else(|| plain(Reason::Busy))
    }

    fn copy(&self, state: &mut State) -> Result<(), Failure> {
        let from = state.progress.from;
        let there = copy::place(self.folder, from);
        // After an update that went back, the services run from the copy, and the package on
        // disk is the one that did not work.
        let in_use = state
            .services
            .iter()
            .filter_map(Managed::service)
            .filter_map(|service| ops::unchanged(self.context, &service).ok())
            .any(|installed| copy::version_of(self.folder, &installed.program).is_some());
        state.from_copy = in_use;
        if !in_use && state.package.method == Method::Linux {
            copy::take_program(
                self.folder,
                &state.package.program(state.package.updater()),
                from,
            )
            .map_err(|(reason, why)| (reason, Some(why)))?;
        } else if !in_use {
            let root = state
                .package
                .root()
                .ok_or_else(|| plain(Reason::CopyFailed))?;
            copy::take(self.folder, &root, from).map_err(|(reason, why)| (reason, Some(why)))?;
        }
        if self.version_at(&there.join("bin").join(state.package.updater())) != Some(from) {
            return Err((
                Reason::CopyFailed,
                Some(format!("The copy at {} does not start.", there.display())),
            ));
        }
        state.copy = Some(there);
        state.go(Stage::Waiting);
        Ok(())
    }

    /// Waits for the holds, stops the workers and has every unit name the copy.
    fn wait(&self, state: &mut State) -> Result<(), Failure> {
        let copy = state
            .copy
            .clone()
            .ok_or_else(|| plain(Reason::CopyFailed))?;
        if !state.now {
            self.wait_for_holds(state)?;
        }
        // The supervisor starts programs of the package for as long as it runs. It lets its
        // own workers finish.
        self.note_answering(state)?;
        for managed in state.services.iter().filter(|service| service.on) {
            let Some(service) = managed.service() else {
                continue;
            };
            if service.kind == Kind::Workers {
                ops::take_out(self.context, &service, &mut std::io::sink())
                    .map_err(told(Reason::WorkersRemain))?;
            }
        }
        for managed in &mut state.services {
            let Some(service) = managed.service() else {
                continue;
            };
            let installed =
                ops::unchanged(self.context, &service).map_err(told(Reason::UnitEdited))?;
            if managed.on && service.kind != Kind::Workers {
                let goal = (self.sign)(service.kind, &installed)
                    .ok()
                    .and_then(|sign| sign.goal);
                managed.joined = self.is_joined(&service, goal.as_ref());
            }
            ops::repoint(
                self.context,
                &service,
                &copy.join("bin").join(&managed.program),
            )
            .map_err(told(Reason::UnitEdited))?;
        }
        state.go(Stage::Installing);
        Ok(())
    }

    fn pid(&self, service: &Service) -> Option<u32> {
        self.context
            .manager()
            .query(&self.context.id(service))
            .running()
    }

    /// What the hub link of the service knows. The link's process is the service, or a child.
    fn link(&self, service: &Service) -> Option<LinkNote> {
        let pid = self.pid(service)?;
        self.folder
            .links(&|pid| self.context.system.alive(pid))
            .into_iter()
            .find(|note| belongs_to(self.context.system, note.pid, pid))
    }

    /// Remembers which targets of the supervisors here answer, before the first is stopped. When
    /// this stage is begun again a supervisor may be on its way out, so the first word stays.
    fn note_answering(&self, state: &mut State) -> Result<(), Failure> {
        for managed in state.services.iter_mut().filter(|service| service.on) {
            if let Some(service) = managed.service()
                && service.kind == Kind::Workers
                && managed.answering.is_empty()
                && let Some(targets) = self.targets(&service)
            {
                managed.answering = targets.answering;
            }
        }
        if self.save(state) {
            Ok(())
        } else {
            Err(plain(Reason::StateUnusable))
        }
    }

    /// What the supervisor of a workers service says about its targets now.
    fn targets(&self, service: &Service) -> Option<supervised::Targets> {
        let installed = ops::entry(self.context, service).installed?;
        supervised::targets(&installed, self.pid(service)?)
    }

    /// Waits until each target that had a worker connected to the hub has one again.
    fn wait_for_workers(&self, managed: &Managed, service: &Service) -> Result<(), Failure> {
        let mut waited = Duration::ZERO;
        loop {
            let now = self.targets(service).unwrap_or_default();
            let missing = |target: &&String| !now.answering.contains(target);
            let Some(target) = managed.answering.iter().find(missing) else {
                return Ok(());
            };
            let gone = self.pid(service).is_none();
            if gone || now.stopped.contains(target) || waited >= self.limits.workers {
                return Err((
                    Reason::NotJoined,
                    Some(format!(
                        "The workers service: no worker of {target} is connected to the hub{}",
                        self.last_words(service)
                    )),
                ));
            }
            self.context.system.sleep(POLL);
            waited += POLL;
        }
    }

    fn is_joined(&self, service: &Service, goal: Option<&Goal>) -> bool {
        self.link(service).is_some_and(|note| note.connected)
            || goal.is_some_and(|goal| ops::has_reached(self.context, service, goal))
    }

    /// Whether the installed service connects this Mac to a hub.
    fn joins(service: &Service, installed: &Installed) -> bool {
        match service.kind {
            Kind::Mac => {
                installed.option("--hub").is_some() || installed.variable("TETHER_HUB").is_some()
            }
            Kind::Hub => installed.arguments.iter().any(|word| word == "--join"),
            Kind::Workers => false,
        }
    }

    fn wait_for_holds(&self, state: &State) -> Result<(), Failure> {
        let mut waited = Duration::ZERO;
        let mut quiet = None;
        loop {
            let mut free = true;
            let mut workers = Workers::default();
            for managed in state.services.iter().filter(|service| service.on) {
                let Some(service) = managed.service() else {
                    continue;
                };
                let Ok(installed) = ops::unchanged(self.context, &service) else {
                    continue;
                };
                let Some(pid) = self.pid(&service) else {
                    continue;
                };
                if state.package.method == Method::Linux {
                    let report = supervised::targets(&installed, pid);
                    free &= !report.as_ref().is_some_and(|targets| targets.held);
                    workers
                        .supervisors
                        .push((pid, report.map(|targets| targets.connected)));
                } else if service.kind == Kind::Workers {
                    free &= self.workers_are_free(&state.progress.id, waited);
                }
                if Self::joins(&service, &installed) {
                    let id = &state.progress.id;
                    match self.link(&service) {
                        // A hold ends with the connection it was given on and does not come
                        // back, so nothing is lost by going on. A link that broke a moment ago
                        // is waited for all the same: the hub's own count is the better word.
                        Some(note) if !note.connected => {
                            free &= now() - note.since >= RECONNECTS_WITHIN;
                        }
                        Some(note) if note.pauses => match note.noted {
                            Some(Noted {
                                id: about,
                                holds: Some(holds),
                            }) if about == *id => free &= holds == 0,
                            _ if waited >= self.limits.pause => {
                                return Err(plain(Reason::CannotPause));
                            }
                            _ => free = false,
                        },
                        _ if waited >= self.limits.pause => {
                            return Err(plain(Reason::CannotPause));
                        }
                        _ => free = false,
                    }
                }
                if service.kind == Kind::Hub {
                    // Restarting the hub ends the holds of every Mac.
                    match self.fleet_holds(&installed) {
                        Some(holds) => free &= holds == 0,
                        None if waited >= self.limits.pause => {
                            return Err(plain(Reason::CannotPause));
                        }
                        None => free = false,
                    }
                }
            }
            if state.package.method == Method::Linux {
                free &= self.workers_paused(state, workers, waited, &mut quiet)?;
            }
            if free {
                return Ok(());
            }
            if waited >= self.limits.holds {
                return Err(plain(Reason::HoldsRemain));
            }
            self.context.system.sleep(POLL);
            waited += POLL;
        }
    }

    /// The supervisor knows which workers are connected. Each worker writes a note after
    /// the hub tells it how many agents still hold a device. Wait for both to agree.
    fn workers_paused(
        &self,
        state: &State,
        mut workers: Workers,
        waited: Duration,
        quiet: &mut Option<(Workers, Duration)>,
    ) -> Result<bool, Failure> {
        let links = self.folder.links(&|pid| self.context.system.alive(pid));
        let connected: Option<usize> = workers.supervisors.iter().map(|(_, count)| *count).sum();
        let mut pending = false;
        let mut free = true;
        for note in links.iter().filter(|note| note.worker && note.connected) {
            workers.links.push(note.pid);
            match &note.noted {
                Some(Noted {
                    id,
                    holds: Some(holds),
                }) if note.pauses && id == &state.progress.id => {
                    free &= *holds == 0;
                }
                _ => pending = true,
            }
        }
        // The hub's request reached at least one worker. A resumed wait may have stopped it.
        let requested = state.progress.by_hub && state.tries == 1;
        if !pending
            && connected.is_some_and(|count| workers.links.len() >= count)
            && (!requested || !workers.links.is_empty())
        {
            // Acknowledged holds count against the hour, never the silence timeout.
            *quiet = None;
            return Ok(free);
        }
        // Directory iteration has no stable order. Reordering the same notes does not
        // buy another minute, whereas a newly connected worker gets its own chance.
        workers.links.sort_unstable();
        let since = match quiet {
            Some((previous, since)) if *previous == workers => *since,
            _ => waited,
        };
        if waited - since >= self.limits.pause {
            return Err(plain(Reason::CannotPause));
        }
        *quiet = Some((workers, since));
        Ok(false)
    }

    /// Whether no agent holds a device of the workers here, by the hub's own count for each. A
    /// worker that says nothing about it is left to its supervisor, which lets it finish.
    fn workers_are_free(&self, update: &str, waited: Duration) -> bool {
        self.folder
            .links(&|pid| self.context.system.alive(pid))
            .iter()
            .filter(|note| note.worker && note.connected && note.pauses)
            .all(|note| match &note.noted {
                Some(Noted {
                    id,
                    holds: Some(holds),
                }) if id == update => *holds == 0,
                _ => waited >= self.limits.pause,
            })
    }

    fn hub_state(&self, installed: &Installed) -> PathBuf {
        installed
            .option("--state-dir")
            .or_else(|| installed.variable("TETHER_HUB_STATE_DIR"))
            .map(PathBuf::from)
            .or_else(|| {
                let state = installed.variable("XDG_STATE_HOME")?;
                Some(PathBuf::from(state).join("tether-hub"))
            })
            .unwrap_or_else(|| self.context.home.default_hub_state())
    }

    /// The devices agents hold on all Macs of the hub, from its private socket.
    fn fleet_holds(&self, installed: &Installed) -> Option<u64> {
        let status = ask_hub(&self.hub_state(installed).join("hub.sock"))?;
        Some(
            status["hosts"]
                .as_array()?
                .iter()
                .filter_map(|host| host["agent_slots"].as_u64())
                .sum(),
        )
    }

    fn install(&self, state: &mut State) -> Result<(), Failure> {
        let to = state
            .progress
            .to
            .ok_or_else(|| plain(Reason::StateUnusable))?;
        let program = state.package.program(state.package.updater());
        // One that a killed updater left behind still has the lock.
        let lock = self.installer_lock(INSTALL_LIMIT)?;
        if state.installer {
            if self.version_at(&program) != Some(to) {
                return Err(plain(Reason::Interrupted));
            }
        } else {
            state.installer = true;
            if !self.save(state) {
                return Err(plain(Reason::StateUnusable));
            }
            let mut tools = Tools {
                folder: self.folder,
                variable: self.variable,
                lock: &lock,
                output: self.folder.fresh_output(),
            };
            state.package.install(to, &mut tools).map_err(|reason| {
                let detail = (state.package.method != Method::Linux).then(|| self.output_place());
                (reason, detail)
            })?;
        }
        match self.version_at(&program) {
            Some(version) if version == to => {}
            Some(version) => {
                return Err((
                    Reason::WrongVersion,
                    Some(format!("{version} is there now. {}", self.output_place())),
                ));
            }
            None => return Err((Reason::InstallFailed, Some(self.output_place()))),
        }
        state.go(Stage::Restarting);
        Ok(())
    }

    fn output_place(&self) -> String {
        format!(
            "What the package manager printed: {}",
            files::shown(&self.folder.output(), &self.context.home.home)
        )
    }

    /// The Macs, then the hub, then the workers, which connect to it.
    fn restart(&self, state: &mut State) -> Result<(), Failure> {
        // Begun twice and still not through: something here ends the updater.
        if state.tries > 2 {
            return Err(plain(Reason::Interrupted));
        }
        let to = state
            .progress
            .to
            .ok_or_else(|| plain(Reason::StateUnusable))?;
        let mut came = Vec::new();
        for managed in state.services.clone() {
            let Some(service) = managed.service() else {
                continue;
            };
            let program = state.package.program(&managed.program);
            if !managed.on {
                ops::repoint(self.context, &service, &program).map_err(told(Reason::NotStarted))?;
                continue;
            }
            let word = service.kind.word();
            let detail = |why: String| Some(format!("The {word} service: {why}"));
            let installed = ops::unchanged(self.context, &service)
                .map_err(|why| (Reason::UnitEdited, detail(why)))?;
            let mut sign = (self.sign)(service.kind, &installed)
                .map_err(|why| (Reason::NotStarted, detail(why)))?;
            if !managed.joined {
                sign.goal = None;
            }
            let runs = ops::entry(self.context, &service).running_version;
            let ran_old =
                self.pid(&service).is_some() && runs.is_none_or(|runs| runs != to.to_string());
            ops::take_out(self.context, &service, &mut std::io::sink())
                .map_err(|why| (Reason::NotStopped, detail(why)))?;
            // A backup is as old as the last moment the old hub ran.
            if service.kind == Kind::Hub && (ran_old || state.backed_up.is_none()) {
                self.back_up(state, &installed)?;
            }
            ops::repoint(self.context, &service, &program)
                .map_err(|why| (Reason::NotStarted, detail(why)))?;
            let up = ops::bring_back(
                self.context,
                &service,
                sign,
                self.limits.answer,
                self.limits.steady,
            )
            .map_err(|why| (Reason::NotStarted, detail(why + &self.last_words(&service))))?;
            if managed.joined && up.reached == Some(false) {
                return Err((
                    Reason::NotJoined,
                    detail(format!("it runs{}", self.last_words(&service))),
                ));
            }
            let runs = ops::entry(self.context, &service).running_version;
            if runs.is_some_and(|runs| Version::parse(&runs) != Some(to)) {
                return Err((Reason::WrongVersion, None));
            }
            self.wait_for_workers(&managed, &service)?;
            came.push((service, up.pid));
        }
        for (service, pid) in came {
            if self.pid(&service) != Some(pid) {
                let word = service.kind.word();
                return Err((
                    Reason::NotStarted,
                    Some(format!("The {word} service ended after it had answered.")),
                ));
            }
        }
        state.finish(Outcome::Updated);
        Ok(())
    }

    /// The last lines a service wrote, for the person at the machine.
    fn last_words(&self, service: &Service) -> String {
        let lines = self
            .context
            .home
            .log_path(self.context.platform, &self.context.identity, service)
            .and_then(|path| log::tail(&path, 5).ok())
            .unwrap_or_default();
        lines
            .iter()
            .fold(String::new(), |text, line| format!("{text}\n  {line}"))
    }

    fn back_up(&self, state: &mut State, installed: &Installed) -> Result<(), Failure> {
        let folder = state
            .backup
            .clone()
            .ok_or_else(|| plain(Reason::BackupNeeded))?;
        let to = folder.join(format!("tether-hub-{}-{}", state.progress.from, now()));
        copy::back_up(&self.hub_state(installed), &to)
            .map_err(|why| (Reason::BackupFailed, Some(why)))?;
        state.backed_up = Some(to);
        if self.save(state) {
            Ok(())
        } else {
            Err(plain(Reason::StateUnusable))
        }
    }

    /// Has every service run the version from before: from the package when that still is the
    /// old one, else from the copy. A service that never stopped running it goes on.
    pub fn go_back(&self, state: &mut State) {
        let from = state.progress.from;
        let intact = self.version_at(&state.package.program(state.package.updater())) == Some(from);
        let mut problems = Vec::new();
        for managed in state.services.clone() {
            let Some(service) = managed.service() else {
                continue;
            };
            // An interrupted wait may already have stopped some services. Restart those,
            // but leave running workers and their active holds alone, even if the service
            // manager could not tell us which version they run.
            if state.progress.failed_at == Some(Stage::Waiting)
                && matches!(
                    state.progress.reason,
                    Some(Reason::CannotPause | Reason::HoldsRemain)
                )
                && self.pid(&service).is_some()
            {
                continue;
            }
            let program = match &state.copy {
                Some(copy) if !intact => copy.join("bin").join(&managed.program),
                _ => state.package.program(&managed.program),
            };
            // One that runs the old version goes on, unless its files were replaced.
            let may_go_on = intact || state.from_copy;
            if let Err(why) = self.return_one(&managed, &service, &program, from, may_go_on) {
                problems.push(format!("The {} service: {why}", service.kind.word()));
            }
        }
        if !problems.is_empty() && state.tries < 3 {
            // The manager may need a moment; the second and third time are the last.
            self.context.system.sleep(Duration::from_secs(10));
            return;
        }
        if !problems.is_empty() {
            state.progress.down = true;
            let before = state
                .detail
                .take()
                .map(|text| text + "\n")
                .unwrap_or_default();
            state.detail = Some(before + &problems.join("\n"));
        }
        if state.progress.reason.is_none() {
            state.failed(Reason::Interrupted, None);
        }
        state.finish(Outcome::Failed);
    }

    /// What the guardian does when no worker gets the update done.
    pub fn last_resort(&self, state: &mut State) {
        state.package.discard_staged(self.folder);
        state.failed(Reason::Interrupted, None);
        if matches!(state.progress.stage, Stage::Checking | Stage::Copying) {
            state.finish(Outcome::Failed);
            return;
        }
        state.go(Stage::Returning);
        state.tries = 3;
        self.go_back(state);
    }

    fn return_one(
        &self,
        managed: &Managed,
        service: &Service,
        program: &Path,
        from: Version,
        may_go_on: bool,
    ) -> Result<(), String> {
        let entry = ops::entry(self.context, service);
        let runs = entry.running_version.as_deref().and_then(Version::parse);
        let goes_on = may_go_on && entry.pid.is_some() && runs == Some(from);
        // The unit first: whatever happens next, it names a program that starts.
        ops::repoint(self.context, service, program)?;
        if !managed.on || goes_on {
            return Ok(());
        }
        let installed = ops::unchanged(self.context, service)?;
        ops::take_out(self.context, service, &mut std::io::sink())?;
        let sign = (self.sign)(service.kind, &installed).unwrap_or_else(|_| Sign::steady());
        ops::bring_back(
            self.context,
            service,
            sign,
            self.limits.answer,
            self.limits.steady,
        )
        .map(drop)
    }
}

/// How long an update waits for a Mac's link to its hub to come back before it goes on without
/// the hub's word, in seconds. No agent holds a device of a Mac that is not connected.
const RECONNECTS_WITHIN: i64 = 120;

/// What `GET /v1/status` on the hub's socket says.
fn ask_hub(socket: &Path) -> Option<serde_json::Value> {
    const LIMIT: u64 = 16 << 20;
    let mut stream = UnixStream::connect(socket).ok()?;
    let within = Some(Duration::from_secs(5));
    stream.set_read_timeout(within).ok()?;
    stream.set_write_timeout(within).ok()?;
    stream
        .write_all(b"GET /v1/status HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut answer = Vec::new();
    stream.take(LIMIT).read_to_end(&mut answer).ok()?;
    let body = answer
        .windows(4)
        .position(|four| four == b"\r\n\r\n")
        .map(|end| &answer[end + 4..])?;
    answer
        .starts_with(b"HTTP/1.1 200 ")
        .then(|| serde_json::from_slice(body).ok())
        .flatten()
}
