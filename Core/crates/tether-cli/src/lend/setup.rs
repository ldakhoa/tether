//! Setting the lending up, changing it and taking it away again. Each part has its own command
//! already (`tether hub`, `tether-fleet worker`, `tether service`); this runs them in order,
//! notes what it made ([`Record`]) and undoes a setup that does not come up.
//!
//! Everything outside this process is reached through [`World`], so the tests run it against
//! private folders and a stand-in for the service manager.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tether_fleet_client::profile::Saved;
use tether_hub::lend::{self as hub, Standing};
use tether_hub_link::baseline::Baseline;
use tether_service::command::{self as service, Prepared, Problem, Situation};
use tether_service::ops::{self, Context, State};
use tether_service::{Kind, Service, files, suffix_for};

use super::plan::{Plan, workers_file};
use super::record::{Folder, Record};

/// The name of the token that `tether borrow` uses on this Mac.
const ACCESS_NAME: &str = "tether lend";
/// A workers file is no longer than this (`tether-fleet worker check`).
const FILE_LIMIT: u64 = 64 * 1024;
/// How long the slots get to open and the hub to list what they make.
const OPEN_WITHIN: u32 = 90;
/// How long a Mac that is short of memory or disk may be before that counts as the answer.
const SHORT_FOR: u32 = 10;
const POLL: u32 = 2;

type Variable<'a> = &'a dyn Fn(&str) -> Option<String>;
/// Checks a service's options with an environment, as `tether service` does.
pub type PrepareWith<'a> =
    dyn Fn(Kind, &[String], &Situation, Variable) -> Result<Prepared<'static>, Problem> + 'a;

/// Runs `tether-fleet worker <words> --json`: whether it succeeded, and what it printed.
pub type RunWorker<'a> = dyn Fn(&[&str]) -> Result<(bool, Value), String> + 'a;

/// The rows of the hub's catalog, for an origin and a token.
pub type ReadCatalog<'a> = dyn Fn(&str, &str) -> Result<Vec<Value>, String> + 'a;

/// This Mac, or a test's stand-in for it.
pub struct World<'a> {
    pub folder: Folder,
    /// The state folder of this Mac's hub.
    pub hub_folder: PathBuf,
    pub saved: Saved,
    /// This Mac's name.
    pub computer: String,
    pub context: Context<'a>,
    pub prepare: &'a PrepareWith<'a>,
    /// The names of the environment's variables, and their values.
    pub names: Vec<String>,
    pub variable: Variable<'a>,
    pub worker: &'a RunWorker<'a>,
    pub catalog: &'a ReadCatalog<'a>,
    /// What a running hub says about itself.
    pub hub_status: &'a dyn Fn(&Path) -> Option<Value>,
    pub pause: &'a dyn Fn(Duration),
    /// Tells the person what is going on.
    pub say: &'a dyn Fn(&str),
}

/// The hub to lend to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hub {
    /// The one on this Mac, made on this port when there is none.
    Here { port: u16 },
    /// One elsewhere, with a Mac's token for each slot.
    There { origin: String, tokens: Vec<String> },
}

/// What a finished setup found from outside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked {
    /// The slots that can take a booking or have one.
    pub open: usize,
    /// Why there are fewer than planned.
    pub short: Option<&'static str>,
    /// What the hub's catalog lists. None when no token could ask.
    pub catalog: Option<Vec<Value>>,
}

/// What [`World::take_down`] did not delete, one sentence each.
pub type Kept = Vec<String>;

/// A sentence for what the workers wait for; None for a word that is no trouble.
pub fn trouble(word: &str) -> Option<&'static str> {
    Some(match word {
        "limit_memory" | "memory_pressure" => {
            "This Mac is short of memory now, so it makes no new device until some is free."
        }
        "low_disk" => {
            "This Mac's disk is nearly full, so it makes no new device until there is space."
        }
        "readings_unavailable" => {
            "This Mac does not say how much memory and disk are free, so it makes no new device."
        }
        "draining" | "pool_draining" => "The devices are being taken back, so no new one is made.",
        "target_stopped" => {
            "Its workers failed three times in a row. tether service logs workers shows why."
        }
        _ => return None,
    })
}

impl World<'_> {
    pub fn record(&self) -> Result<Option<Record>, String> {
        Record::load(&self.folder)
    }

    pub fn hub_service(&self, folder: &Path) -> Service {
        let default = self.context.home.default_hub_state();
        Service::new(Kind::Hub, suffix_for(folder, Some(&default)))
    }

    fn workers_service(&self) -> Service {
        Service::new(Kind::Workers, None)
    }

    /// The installed service of this Mac's workers, when it runs the file of the lending.
    pub fn own_workers(&self) -> Result<ops::Entry, String> {
        let entry = ops::entry(&self.context, &self.workers_service());
        if let Some(installed) = &entry.installed {
            let options = service::own_options(Kind::Workers, &installed.arguments);
            let file = self.folder.workers();
            if options.first().map(PathBuf::from) != Some(file) {
                return Err("This Mac already runs disposable workers as a service, from a workers file of its own. A create target in that file lends devices the same way (docs/fleet-disposable-workers.md). To use tether lend instead, remove that service first: tether service remove workers.".into());
            }
        }
        Ok(entry)
    }

    /// The option that names the state folder of a hub that is not in the usual one.
    pub fn state_option(&self, folder: &Path) -> Vec<String> {
        if self.hub_service(folder).suffix.is_none() {
            return Vec::new();
        }
        vec!["--state-dir".into(), folder.to_string_lossy().into_owned()]
    }

    /// Runs `tether service <words>`. What it prints is kept for the failure.
    fn service(&self, kind: Kind, words: Vec<String>) -> Result<(), String> {
        // The hub made here listens on this Mac alone. A variable of this shell, such as
        // TETHER_HUB_LISTEN, must not open it by accident.
        let allowed = |name: &str| kind != Kind::Hub || !name.starts_with("TETHER_HUB_");
        let variable = |name: &str| {
            if allowed(name) {
                (self.variable)(name)
            } else {
                None
            }
        };
        let names: Vec<String> = (self.names.iter())
            .filter(|name| allowed(name))
            .cloned()
            .collect();
        let prepare = |kind: Kind, options: &[String], situation: &Situation| {
            (self.prepare)(kind, options, situation, &|name: &str| {
                situation.variable(name, &variable)
            })
        };
        let request = service::parse(&words, None)?;
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let status = service::run_in(
            &self.context,
            &request,
            &prepare,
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
            format!("{} did not come up.", kind.spoken())
        } else {
            said
        })
    }

    fn service_words(&self, verb: &str, kind: Kind, hub: Option<&Path>) -> Vec<String> {
        let mut words = vec![verb.to_owned(), kind.word().to_owned()];
        match hub {
            Some(folder) if verb == "install" => words.extend(self.state_option(folder)),
            // Other hubs may be installed here: name this one.
            Some(folder) => {
                words.extend(["--state-dir".into(), folder.to_string_lossy().into_owned()]);
            }
            None => {}
        }
        words
    }

    fn worker_file(&self, verb: &str, more: &[&str]) -> Result<(bool, Value), String> {
        let file = self.folder.workers();
        let mut words = vec![verb, files::text(&file)?];
        words.extend(more);
        (self.worker)(&words)
    }

    /// What `tether-fleet worker status` says; None before the workers are set up.
    pub fn worker_status(&self) -> Option<Value> {
        if !self.folder.workers().is_file() || !self.folder.pool().is_dir() {
            return None;
        }
        self.worker_file("status", &[]).ok().map(|(_, said)| said)
    }

    /// Whether a supervisor runs that no service started: `tether lend --foreground`.
    pub fn runs_in_a_terminal(&self) -> Result<bool, String> {
        let served = self.own_workers()?.state == State::Running;
        Ok(!served
            && self
                .worker_status()
                .is_some_and(|status| status["running"] == true))
    }

    fn wanted(&self, plan: &Plan, origin: &str) -> Value {
        workers_file(plan, origin, &self.folder.0)
    }

    fn written(&self) -> Result<Option<Value>, String> {
        let text = files::read_own(&self.folder.workers(), FILE_LIMIT)?;
        // A file somebody broke is replaced like one that differs.
        Ok(text.map(|text| serde_json::from_str(&text).unwrap_or_default()))
    }

    /// Where a hub answers. The hub of this Mac says so itself.
    fn origin(&self, hub: &Hub) -> Result<String, String> {
        match hub {
            Hub::Here { .. } => hub::address(&self.hub_folder),
            Hub::There { origin, .. } => Ok(origin.clone()),
        }
    }

    /// Whether everything is as `plan` wants it and runs.
    pub fn is_done(&self, plan: &Plan, hub: &Hub) -> Result<bool, String> {
        let Some(record) = self.record()? else {
            return Ok(false);
        };
        let Some(written) = self.written()? else {
            return Ok(false);
        };
        let up = match hub {
            Hub::Here { .. } => {
                hub::look(&self.hub_folder)? != Standing::Nothing
                    && (self.hub_status)(&self.hub_folder).is_some()
                    && self.lost_macs(&record)?.is_empty()
                    && self.has_access(&record)?
            }
            // A token file with other tokens is a change.
            Hub::There { tokens, .. } => {
                let mut same = true;
                let total = usize::from(plan.room.total);
                for (index, token) in tokens.iter().take(total).enumerate() {
                    let kept = files::read_own(&self.folder.token(index + 1), FILE_LIMIT)?;
                    same &= kept.as_deref() == Some(token);
                }
                same
            }
        };
        Ok(up
            && written == self.wanted(plan, &self.origin(hub)?)
            && self.own_workers()?.state == State::Running)
    }

    /// Whether the token made for `tether borrow` is still saved here and good at the hub. True
    /// when none was made.
    fn has_access(&self, record: &Record) -> Result<bool, String> {
        let (Some(folder), Some(id)) = (&record.hub_folder, &record.access) else {
            return Ok(true);
        };
        Ok(hub::known(folder, &[], id)?.1 && self.saved.token(&record.hub)?.is_some())
    }

    /// The slots whose Mac somebody removed from the hub.
    fn lost_macs(&self, record: &Record) -> Result<Vec<usize>, String> {
        let Some(folder) = &record.hub_folder else {
            return Ok(Vec::new());
        };
        let (there, _) = hub::known(folder, &record.slots, "")?;
        Ok((there.iter().enumerate())
            .filter(|(_, there)| !**there)
            .map(|(index, _)| index)
            .collect())
    }

    /// Refuses what [`World::apply`] could not do, before anybody is asked.
    pub fn check_first(&self, hub: &Hub) -> Result<(), String> {
        self.own_workers()?;
        let record = self.record()?;
        if self.runs_in_a_terminal()? {
            return Err(
                "tether lend --foreground runs in a terminal. Stop it there with Control-C first."
                    .into(),
            );
        }
        if let Some(record) = &record {
            let same = match hub {
                Hub::Here { .. } => record.is_hub_in(&self.hub_folder),
                Hub::There { origin, .. } => record.hub_folder.is_none() && record.hub == *origin,
            };
            if !same {
                return Err("This Mac lends its devices to another hub. Run tether lend remove first, then lend them to this one.".into());
            }
        }
        let Hub::Here { port } = hub else {
            return Ok(());
        };
        let made = record.is_some_and(|record| record.made_hub.is_some());
        let folder = self.hub_folder.display();
        match hub::look(&self.hub_folder)? {
            Standing::Unowned if !made => Err(format!(
                "The hub in {folder} has no administrator yet. Run tether hub admin init, or tether hub init to set it up in full, then tether lend again."
            )),
            Standing::Nothing => {
                // Anything that answers there would pass for the hub.
                std::net::TcpListener::bind(("127.0.0.1", *port))
                    .map(drop)
                    .map_err(|_| {
                        format!("Port {port} of this Mac is in use. Choose another with --port.")
                    })
            }
            Standing::Ready { .. }
                if !made
                    && (self.hub_status)(&self.hub_folder).is_none()
                    && !matches!(
                        ops::entry(&self.context, &self.hub_service(&self.hub_folder)).state,
                        State::Running
                    ) =>
            {
                Err(format!(
                    "There is a hub in {folder}, but it does not run. Start it with tether service install hub{}, then run tether lend again.",
                    self.state_option(&self.hub_folder)
                        .iter()
                        .map(|word| format!(" {}", ops::quoted(word)))
                        .collect::<String>()
                ))
            }
            _ => Ok(()),
        }
    }

    /// Sets up what `plan` says, or changes what is there into it. With `services` the hub made
    /// here and the workers are installed as services; without, their caller runs them.
    /// A first setup that fails leaves nothing behind.
    pub fn apply(&self, plan: &Plan, hub: &Hub, services: bool) -> Result<Record, String> {
        let first = self.written()?.is_none();
        let mut record = match self.record()? {
            Some(record) => record,
            None => match hub {
                Hub::Here { .. } => Record::new(String::new(), Some(self.hub_folder.clone())),
                Hub::There { origin, .. } => Record::new(origin.clone(), None),
            },
        };
        match self.apply_to(&mut record, plan, hub, services) {
            Ok(()) => Ok(record),
            Err(error) if first => Err(self.undone(&mut record, error)),
            Err(error) => Err(error),
        }
    }

    /// Takes a first setup back after `error` and says so.
    pub fn undone(&self, record: &mut Record, error: String) -> String {
        (self.say)("That did not work. Taking back what was set up…");
        match self.take_down(record) {
            Ok(_) => format!("{error}\nNothing was left behind."),
            Err(left) => format!(
                "{error}\nTaking it back stopped too: {left}\nRun tether lend remove to finish that."
            ),
        }
    }

    fn apply_to(
        &self,
        record: &mut Record,
        plan: &Plan,
        hub: &Hub,
        services: bool,
    ) -> Result<(), String> {
        record.save(&self.folder)?;
        if let Hub::Here { port } = hub {
            self.set_up_hub(record, *port, services)?;
        }
        let origin = self.origin(hub)?;
        let before = std::mem::replace(&mut record.hub, origin.clone());
        self.save_access(record, &before)?;
        record.save(&self.folder)?;

        let wanted = self.wanted(plan, &origin);
        let lost = self.lost_macs(record)?;
        let changes = self.written()?.is_some_and(|written| written != wanted) || !lost.is_empty();
        if changes {
            self.empty()?;
        }
        self.join(record, hub, usize::from(plan.room.total), &lost)?;
        files::write_private(
            &self.folder.workers(),
            &serde_json::to_string_pretty(&wanted).map_err(|error| error.to_string())?,
        )?;
        for verb in ["setup", "check"] {
            let (ok, said) = self.worker_file(verb, &[])?;
            if !ok {
                return Err(problems(&said));
            }
        }
        if services {
            (self.say)("Starting the workers…");
            self.start_workers()?;
        }
        Ok(())
    }

    fn set_up_hub(&self, record: &mut Record, port: u16, services: bool) -> Result<(), String> {
        let folder = &self.hub_folder;
        if hub::look(folder)? == Standing::Nothing
            || (record.made_hub.is_some() && hub::look(folder)? == Standing::Unowned)
        {
            (self.say)("Setting up a hub that only this Mac reaches…");
            let port = record.made_hub.unwrap_or(port);
            record.made_hub = Some(port);
            record.save(&self.folder)?;
            hub::make(folder, port)?;
        }
        if services && record.made_hub.is_some() && (self.hub_status)(folder).is_none() {
            self.start(Kind::Hub, self.hub_service(folder), Some(folder), &[])?;
        }
        Ok(())
    }

    /// Installs a service, or starts one that is installed. `options` are the program's own.
    fn start(
        &self,
        kind: Kind,
        service: Service,
        hub: Option<&Path>,
        options: &[String],
    ) -> Result<(), String> {
        let verb = match ops::entry(&self.context, &service).state {
            State::Running => return Ok(()),
            State::Stopped | State::NotLoaded => "start",
            // An install replaces a unit that does not work.
            State::NotInstalled | State::Broken(_) => "install",
        };
        let mut words = self.service_words(verb, kind, hub);
        if verb == "install" {
            words.extend(options.iter().cloned());
        }
        self.service(kind, words)
    }

    fn start_workers(&self) -> Result<(), String> {
        let file = files::text(&self.folder.workers())?.to_owned();
        self.start(Kind::Workers, self.workers_service(), None, &[file])
    }

    /// The token `tether borrow` uses on this Mac, and the hub it asks. What the person saved
    /// for another hub stays.
    fn save_access(&self, record: &mut Record, before: &str) -> Result<(), String> {
        let origin = record.hub.clone();
        if let Some(folder) = record.hub_folder.clone() {
            let moved = before != origin && !before.is_empty();
            let mut token = self.saved.token(if moved { before } else { &origin })?;
            if let Some(id) = &record.access
                && !hub::known(&folder, &[], id)?.1
            {
                // Somebody revoked it: it is of no use, and a new one is made.
                (record.access, token) = (None, None);
            }
            match (&token, &record.access) {
                (Some(token), Some(_)) if moved => self.saved.save_token(&origin, token)?,
                // Ours, or one the person has for this hub already.
                (Some(_), _) => {}
                (None, old) => {
                    if let Some(old) = old {
                        hub::take_back(&folder, &[], std::slice::from_ref(old))?;
                    }
                    if let Some((id, token)) = hub::add_access(&folder, ACCESS_NAME)? {
                        record.access = Some(id);
                        record.save(&self.folder)?;
                        self.saved.save_token(&origin, &token)?;
                    } else {
                        record.access = None;
                    }
                }
            }
        }
        match self.saved.origin()? {
            Some(saved) if saved == origin => {}
            Some(saved) if !(record.saved_origin && saved == before) => {
                record.saved_origin = false;
            }
            _ => {
                self.saved.save_origin(&origin)?;
                record.saved_origin = true;
            }
        }
        Ok(())
    }

    /// Whether `tether borrow` without `--hub` asks this hub.
    pub fn is_usual_hub(&self, record: &Record) -> bool {
        self.saved.origin().ok().flatten().as_deref() == Some(&*record.hub)
    }

    /// Joins a Mac to the hub for each slot, and takes away those of slots there are no more.
    fn join(
        &self,
        record: &mut Record,
        hub: &Hub,
        total: usize,
        lost: &[usize],
    ) -> Result<(), String> {
        files::private_folder(&self.folder.tokens())?;
        for index in lost {
            files::remove(&self.folder.token(index + 1))?;
        }
        if let Hub::There { tokens, .. } = hub {
            for (index, token) in tokens.iter().take(total).enumerate() {
                files::write_private(&self.folder.token(index + 1), token)?;
            }
        } else {
            for index in 0..total {
                let path = self.folder.token(index + 1);
                if record.slots.len() > index && path.is_file() {
                    continue;
                }
                let (id, token) = hub::add_slot(&self.hub_folder, &self.computer, index as u8 + 1)?;
                // Noted before its token is kept: whatever happens next, `remove` finds it.
                let replaced = if record.slots.len() > index {
                    Some(std::mem::replace(&mut record.slots[index], id))
                } else {
                    record.slots.push(id);
                    None
                };
                record.save(&self.folder)?;
                // A Mac that somebody removed from the hub leaves its id to the new one.
                let replaced = replaced.filter(|old| *old != record.slots[index]);
                hub::take_back(&self.hub_folder, &Vec::from_iter(replaced), &[])?;
                files::write_private(&path, &token)?;
            }
            if record.slots.len() > total {
                let extra = record.slots.split_off(total);
                hub::take_back(&self.hub_folder, &extra, &[])?;
                record.save(&self.folder)?;
            }
        }
        for slot in total + 1..=usize::from(super::plan::MOST) {
            files::remove(&self.folder.token(slot))?;
        }
        Ok(())
    }

    /// Stops the workers and deletes every device they made, then the pool's own folders. Held
    /// devices get the time their holds may still take.
    fn empty(&self) -> Result<(), String> {
        self.stop_workers()?;
        let pool = self.folder.pool();
        if pool.is_dir() {
            if !saved_devices(&pool)?.is_empty() {
                return Err(format!(
                    "Devices are saved in {}. Remove them with tether-fleet baseline remove, then run this again.",
                    pool.display()
                ));
            }
            let (clean, said) = self.worker_file("empty", &["--apply"])?;
            if !clean {
                return Err(format!(
                    "Some of the lent devices could not be deleted, so everything was left as it is: {}",
                    problems(&said)
                ));
            }
        }
        for folder in [pool, self.folder.state()] {
            delete_folder(&folder)?;
        }
        Ok(())
    }

    /// Stops the workers and takes their service out, so that they do not come back at the next
    /// login.
    pub fn stop_workers(&self) -> Result<bool, String> {
        let entry = self.own_workers()?;
        if entry.state == State::NotInstalled {
            return Ok(false);
        }
        let held = (self.worker_status()).map_or(0, |status| held(&status));
        (self.say)(&match held {
            0 => "Stopping the workers…".to_owned(),
            1 => "Waiting for 1 held device to come back, at most 10 minutes…".to_owned(),
            held => format!("Waiting for {held} held devices to come back, at most 10 minutes…"),
        });
        self.service(
            Kind::Workers,
            self.service_words("remove", Kind::Workers, None),
        )?;
        Ok(true)
    }

    /// Deletes what the lending made, and only that.
    pub fn take_down(&self, record: &mut Record) -> Result<Kept, String> {
        let mut kept = Vec::new();
        self.stop_workers()?;
        let pool = self.folder.pool();
        let keeps_pool = pool.is_dir() && !saved_devices(&pool)?.is_empty();
        if keeps_pool {
            if self.folder.workers().is_file() {
                let (clean, said) = self.worker_file("empty", &["--apply"])?;
                if !clean {
                    return Err(problems(&said));
                }
            }
            kept.push(format!(
                "The devices you saved stay in {}. tether-fleet baseline remove deletes them.",
                pool.display()
            ));
        } else if self.folder.workers().is_file() {
            self.empty()?;
        }
        if let Some(folder) = record.hub_folder.clone() {
            kept.extend(self.leave_hub(record, &folder)?);
        }
        if !record.hub.is_empty() {
            if record.access.take().is_some() {
                self.saved.forget_token(&record.hub)?;
            }
            if record.saved_origin && self.is_usual_hub(record) {
                self.saved.forget_origin()?;
            }
        }
        self.delete_log(&self.workers_service())?;
        delete_folder(&self.folder.tokens())?;
        if !keeps_pool {
            files::remove(&self.folder.workers())?;
        }
        Record::delete(&self.folder)?;
        // Anything else in it is not ours; then the folder stays.
        let _ = std::fs::remove_dir(&self.folder.0);
        Ok(kept)
    }

    /// Removes the slots and the token from this Mac's hub, and the hub itself when the lending
    /// made it and nobody else uses it.
    fn leave_hub(&self, record: &mut Record, folder: &Path) -> Result<Option<String>, String> {
        if hub::look(folder)? == Standing::Nothing {
            record.made_hub = None;
            return Ok(None);
        }
        hub::take_back(
            folder,
            &record.slots,
            &Vec::from_iter(record.access.clone()),
        )?;
        record.slots.clear();
        record.save(&self.folder)?;
        let stays = |why: &str| Some(format!("The hub in {} stays: {why}.", folder.display()));
        let Some(port) = record.made_hub else {
            return Ok(stays("it was there before"));
        };
        if let Some(reason) = hub::shared(folder, port) {
            return Ok(stays(reason));
        }
        let service = self.hub_service(folder);
        let served = ops::entry(&self.context, &service).state != State::NotInstalled;
        if served {
            self.service(
                Kind::Hub,
                self.service_words("remove", Kind::Hub, Some(folder)),
            )?;
        }
        if (self.hub_status)(folder).is_some() {
            return Ok(stays("it runs in a terminal"));
        }
        let Some(reason) = hub::unmake(folder, port)? else {
            self.delete_log(&service)?;
            record.made_hub = None;
            return Ok(None);
        };
        if served {
            self.start(Kind::Hub, service, Some(folder), &[])?;
        }
        Ok(stays(reason))
    }

    /// Deletes the log of a service that is gone.
    fn delete_log(&self, service: &Service) -> Result<(), String> {
        let context = &self.context;
        let log = (context.home).log_path(context.platform, &context.identity, service);
        if let Some(log) = log {
            files::remove(&log)?;
            files::remove(&tether_service::log::older(&log))?;
        }
        Ok(())
    }

    /// Looks from outside at what was set up: the slots are open, and the hub lists what they
    /// make. A Mac that is short of memory or disk now is set up all the same. `go_on` is asked
    /// each time whether there is still something to wait for.
    pub fn check(
        &self,
        record: &Record,
        total: usize,
        go_on: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<Checked, String> {
        let token = self.saved.token(&record.hub)?;
        let mut waited = 0;
        loop {
            go_on()?;
            let status = self.worker_status().unwrap_or_default();
            let open = usable(&status);
            let short = short(&status);
            if gave_up(&status) {
                return Err(short.unwrap_or_default().into());
            }
            let catalog = match &token {
                Some(token) => match (self.catalog)(&record.hub, token) {
                    Ok(rows) => Some(rows),
                    Err(error) if waited >= OPEN_WITHIN => return Err(error),
                    Err(_) => Some(Vec::new()),
                },
                None => None,
            };
            let listed = catalog.as_ref().is_none_or(|rows| !rows.is_empty());
            let blocked = short.is_some() && waited >= SHORT_FOR;
            if (open >= total && listed) || blocked || (waited >= OPEN_WITHIN && open > 0 && listed)
            {
                return Ok(Checked {
                    open,
                    short: short.filter(|_| open < total),
                    catalog,
                });
            }
            if waited >= OPEN_WITHIN {
                return Err(if open == 0 {
                    "No worker reached the hub within 90 seconds. tether service logs workers shows why.".into()
                } else {
                    "The workers are open, but the hub does not list what they make. tether hub status shows whether it let them in.".into()
                });
            }
            (self.pause)(Duration::from_secs(POLL.into()));
            waited += POLL;
        }
    }
}

/// The devices that somebody saved in the pool of the lending. A setup that was cut off can leave
/// the pool's folder empty; nothing is saved there.
fn saved_devices(pool: &Path) -> Result<Vec<Baseline>, String> {
    if std::fs::read_dir(pool).is_ok_and(|mut entries| entries.next().is_none()) {
        return Ok(Vec::new());
    }
    Baseline::list(pool).map_err(str::to_owned)
}

fn delete_folder(folder: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("Could not delete {}: {error}", folder.display()))
        }
        _ => Ok(()),
    }
}

fn slots(status: &Value) -> impl Iterator<Item = &Value> {
    status["slots"].as_array().into_iter().flatten()
}

pub fn held(status: &Value) -> usize {
    slots(status).filter(|slot| slot["state"] == "held").count()
}

/// The slots a booking can reach, and those that have one.
pub fn usable(status: &Value) -> usize {
    slots(status)
        .filter(|slot| slot["bookable"] == true || slot["state"] == "held")
        .count()
}

fn gave_up(status: &Value) -> bool {
    (status["targets"].as_array().into_iter().flatten()).any(|target| target["stopped"] == true)
}

/// Why the workers open nothing now.
pub fn short(status: &Value) -> Option<&'static str> {
    if gave_up(status) {
        return trouble("target_stopped");
    }
    trouble(status["fill"]["waiting_for"].as_str()?)
}

/// What a command of `tether-fleet worker` found wrong, from its JSON.
fn problems(said: &Value) -> String {
    let lines: Vec<&str> = [&said["problems"], &said["report"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if lines.is_empty() {
        "tether-fleet worker did not say why.".into()
    } else {
        lines.join(" ")
    }
}
