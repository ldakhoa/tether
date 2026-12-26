//! `tether lend`: lets others, and agents, borrow devices that this Mac makes for them. It looks
//! at the Mac, proposes what fits, asks once, and sets up the hub, the workers and this user's
//! own access. `tether borrow` is the other half (docs/fleet-lend-and-borrow.md).

mod foreground;
mod look;
mod plan;
mod record;
mod setup;
#[cfg(test)]
mod tests;

use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value, json};
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::library;
use tether_fleet_client::profile::Saved;
use tether_hub::lend as hub;
use tether_service::command as service;
use tether_service::manager::Live;
use tether_service::ops::{Context, State};
use tether_service::{Home, Identity, Platform, files};

use crate::render::print_json;
use crate::session::{Failure, exit};
use crate::terminal;
pub(crate) use look::syncs_pasteboard;
use plan::{Facts, Plan, devices};
use record::{Folder, Record};
use setup::{Checked, Hub, World};

/// Where a hub's state is when no option says so, as for `tether hub`.
const HUB_FOLDER_VARIABLE: &str = "TETHER_HUB_STATE_DIR";
const AGENT_COMMAND: &str = "tether-fleet setup agent claude-code --allow-devices --write";
/// The most of a file with tokens that is read.
const TOKENS_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verb {
    #[default]
    Lend,
    Status,
    Stop,
    Remove,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    pub yes: bool,
    pub devices: Option<u8>,
    /// A hub elsewhere, and the file with a Mac's token for each device.
    pub hub: Option<String>,
    pub hub_token_file: Option<String>,
    /// The port of the hub that is made here.
    pub port: Option<u16>,
    pub allow_installs: bool,
    pub foreground: bool,
    /// The state folder of this Mac's hub.
    pub state_dir: Option<String>,
}

impl Request {
    /// Refuses words and options that do not go together.
    pub fn checked(self) -> Result<Self, String> {
        let only_verb = Self {
            verb: self.verb,
            yes: self.yes && self.verb == Verb::Remove,
            ..Self::default()
        };
        if self.verb != Verb::Lend && self != only_verb {
            return Err(match self.verb {
                Verb::Remove => "lend remove takes --yes and --json only",
                Verb::Stop => "lend stop takes --json only",
                _ => "lend status takes --json only",
            }
            .into());
        }
        if self.hub.is_some() != self.hub_token_file.is_some() {
            return Err("--hub and --hub-token-file go together: the file holds a Mac's token of that hub for each device, one on each line".into());
        }
        if self.hub.is_some() && (self.port.is_some() || self.state_dir.is_some()) {
            return Err(
                "--port and --state-dir are for a hub on this Mac; leave them out with --hub"
                    .into(),
            );
        }
        Ok(self)
    }
}

/// Runs the command and returns its exit status.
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

/// Runs the request on this Mac.
fn live(request: &Request, json: bool) -> Result<i32, Failure> {
    if !cfg!(target_os = "macos") {
        return Err(failed(
            "tether lend works on a Mac. A Linux machine lends Android devices that were set up before, with tether-fleet worker (docs/fleet-disposable-workers.md).",
        ));
    }
    let variable = |name: &str| std::env::var(name).ok();
    tether_service::refuse_root(variable, "tether lend").map_err(failed)?;
    let home = Home::from_environment(variable)
        .ok_or_else(|| failed("HOME is not set to an absolute folder."))?;
    let folder = Folder::of(&home);
    let program = crate::service::fleet_program().map_err(failed)?;
    let worker = |words: &[&str]| run_worker(&program, words);
    let context = Context {
        platform: Platform::current(),
        identity: (crate::service::service_identity())
            .unwrap_or_else(|| Identity::from_environment(variable)),
        system: &Live,
        user: tether_service::user_name(variable),
        command: "tether service".into(),
        home,
    };
    let mut world = World {
        hub_folder: context.home.default_hub_state(),
        folder,
        saved: Saved::of_user().map_err(failed)?,
        computer: crate::hub::mac_name(),
        context,
        prepare: &crate::service::prepare,
        names: std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .collect(),
        variable: &variable,
        worker: &worker,
        catalog: &catalog,
        hub_status: &hub::status,
        pause: &std::thread::sleep,
        // A terminal that was closed must not end this before the workers have finished.
        say: &|text| drop(writeln!(std::io::stderr(), "{text}")),
    };
    match request.verb {
        Verb::Status => status(&world, json),
        Verb::Stop => stop(&world, json),
        Verb::Remove => remove(&world, request.yes, json),
        Verb::Lend => {
            let chosen = (request.state_dir.clone())
                .or_else(|| variable(HUB_FOLDER_VARIABLE).filter(|folder| !folder.is_empty()));
            if let Some(chosen) = chosen {
                let current = std::env::current_dir().unwrap_or_default();
                world.hub_folder = files::absolute(&chosen, &world.context.home.home, &current);
            } else if let Some(used) =
                (world.record().map_err(failed)?).and_then(|record| record.hub_folder)
            {
                world.hub_folder = used;
            }
            let facts = look::facts(&world.folder.0);
            let ask = |text: &str| terminal::confirm(text, "Lend them? [y/N] ");
            lend(&world, request, &facts, &ask, &program, json)
        }
    }
}

/// Runs `tether-fleet worker <words> --json`.
fn run_worker(program: &Path, words: &[&str]) -> Result<(bool, Value), String> {
    let output = std::process::Command::new(program)
        .arg("worker")
        .args(words)
        .arg("--json")
        .env_remove("TETHER_HUB_TOKEN")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("Could not run {}: {error}", program.display()))?;
    let success = output.status.success();
    match serde_json::from_slice(&output.stdout) {
        Ok(said) => Ok((success, said)),
        Err(_) => {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.trim().trim_start_matches("tether-fleet: ");
            Err(if said.is_empty() {
                format!("tether-fleet worker {} ended without an answer.", words[0])
            } else {
                said.to_owned()
            })
        }
    }
}

/// The devices the hub at `origin` says its Macs can make for the holder of `token`.
fn catalog(origin: &str, token: &str) -> Result<Vec<Value>, String> {
    let client = HttpClient::hub(origin, "--hub", Some(token))?;
    let answer = library::catalog(&client, &Map::new()).map_err(|problem| problem.to_string())?;
    Ok(answer["items"].as_array().cloned().unwrap_or_default())
}

/// The hub to lend to, from the options and what an earlier run used.
fn chosen_hub(world: &World, request: &Request) -> Result<Hub, Failure> {
    let usage = |message: String| Failure::new(exit::USAGE, message);
    if let (Some(origin), Some(path)) = (&request.hub, &request.hub_token_file) {
        // Checks the address as every client does; nothing is sent.
        let origin = HttpClient::hub(origin, "--hub", Some("lend-check"))
            .map_err(usage)?
            .hub_origin();
        let path = files::absolute(
            path,
            &world.context.home.home,
            &std::env::current_dir().unwrap_or_default(),
        );
        service::check_private_file(&path, "The token file").map_err(usage)?;
        let tokens: Vec<String> = files::read_own(&path, TOKENS_LIMIT)
            .map_err(usage)?
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        if tokens.is_empty() {
            return Err(usage("The token file is empty. Put a Mac's token of the hub on each line, one for each device: tether hub host add <name> makes one there.".into()));
        }
        return Ok(Hub::There {
            origin: origin.trim_end_matches('/').to_owned(),
            tokens,
        });
    }
    match world.record().map_err(failed)? {
        // Lent to a hub elsewhere before: the tokens are here.
        Some(record) if record.hub_folder.is_none() => {
            let mut tokens = Vec::new();
            for slot in 1..=usize::from(plan::MOST) {
                match files::read_own(&world.folder.token(slot), TOKENS_LIMIT).map_err(failed)? {
                    Some(token) => tokens.push(token),
                    None => break,
                }
            }
            Ok(Hub::There {
                origin: record.hub,
                tokens,
            })
        }
        _ => Ok(Hub::Here {
            port: request.port.unwrap_or(tether_hub::DEFAULT_PORT),
        }),
    }
}

/// What to lend to `hub`, which may have a token for fewer devices than this Mac carries.
fn planned(facts: &Facts, request: &Request, hub: &Hub) -> Result<Plan, Failure> {
    let plan = |asked| plan::plan(facts, asked, request.allow_installs).map_err(failed);
    let first = plan(request.devices)?;
    let Hub::There { tokens, .. } = hub else {
        return Ok(first);
    };
    let tokens = u8::try_from(tokens.len()).unwrap_or(plan::MOST);
    if first.room.total <= tokens {
        return Ok(first);
    }
    if request.devices.is_some() {
        return Err(Failure::new(
            exit::USAGE,
            format!(
                "The token file has {tokens} tokens, and each device needs one of its own. tether hub host add <name> makes one on the hub."
            ),
        ));
    }
    let mut fewer = plan(Some(tokens))?;
    fewer.notes.push(format!(
        "This Mac can lend {}. The token file has a token for {tokens} of them.",
        devices(first.room.total)
    ));
    Ok(fewer)
}

/// `tether lend`: proposes, asks, sets up and checks. `ask` shows the proposal and gives the
/// person's answer, or None when nobody is there.
fn lend(
    world: &World,
    request: &Request,
    facts: &Facts,
    ask: &dyn Fn(&str) -> Option<bool>,
    program: &Path,
    json: bool,
) -> Result<i32, Failure> {
    let hub = chosen_hub(world, request)?;
    let plan = planned(facts, request, &hub)?;
    world.check_first(&hub).map_err(failed)?;
    let first = !world.folder.workers().is_file();
    let changed = request.foreground || !world.is_done(&plan, &hub).map_err(failed)?;
    if changed && !request.yes {
        let text = proposal(world, facts, &plan, &hub, !first, request.foreground);
        let answer = if json { None } else { ask(&text) };
        match answer {
            Some(true) => {}
            Some(false) => {
                println!("Nothing was changed.");
                return Ok(exit::OK);
            }
            None => {
                if json {
                    let mut said = planned_json(facts, &plan);
                    said["applied"] = false.into();
                    print_json(&said);
                } else {
                    println!("{text}\n");
                }
                return Err(Failure::new(
                    exit::USAGE,
                    "Nothing was changed: nobody is at a terminal to say yes. Run it again with --yes.",
                ));
            }
        }
    }
    if request.foreground {
        return in_terminal(world, facts, &plan, &hub, program, json);
    }
    let kept = world.record().map_err(failed)?.filter(|_| !changed);
    let mut record = match kept {
        Some(record) => record,
        None => world.apply(&plan, &hub, true).map_err(failed)?,
    };
    let checked = match world.check(&record, plan.room.total.into(), &mut || Ok(())) {
        Ok(checked) => checked,
        Err(error) if first => return Err(failed(world.undone(&mut record, error))),
        Err(error) => return Err(failed(error)),
    };
    let said = Said {
        facts,
        plan: &plan,
        record: &record,
        checked: &checked,
        usual: world.is_usual_hub(&record),
        opened: record.hub_folder.as_deref().and_then(hub::opened),
    };
    if json {
        let mut said = said.json();
        said["applied"] = true.into();
        said["changed"] = changed.into();
        print_json(&said);
    } else {
        if !changed {
            println!("Nothing to change.");
        }
        print!("{}", said.text());
    }
    Ok(exit::OK)
}

/// `--foreground`: sets up the same without services and runs it here.
fn in_terminal(
    world: &World,
    facts: &Facts,
    plan: &Plan,
    hub: &Hub,
    program: &Path,
    json: bool,
) -> Result<i32, Failure> {
    let workers = world.own_workers().map_err(failed)?;
    if workers.state != State::NotInstalled {
        return Err(failed(
            "This Mac lends its devices as a service already. tether lend status shows it, and tether lend stop ends it.",
        ));
    }
    let first = !world.folder.workers().is_file();
    let mut record = world.apply(plan, hub, false).map_err(failed)?;
    let own_hub = (record.hub_folder.as_deref())
        .filter(|folder| record.made_hub.is_some() && (world.hub_status)(folder).is_none());
    let started = foreground::run(own_hub, program, &world.folder.workers());
    let started = started.and_then(|mut running| {
        match world.check(&record, plan.room.total.into(), &mut || running.goes_on()) {
            Ok(checked) => Ok((running, checked)),
            Err(error) => {
                running.stop(world.say);
                Err(error)
            }
        }
    });
    let (running, checked) = match started {
        Ok(started) => started,
        Err(error) if first => return Err(failed(world.undone(&mut record, error))),
        Err(error) => return Err(failed(error)),
    };
    let said = Said {
        facts,
        plan,
        record: &record,
        checked: &checked,
        usual: world.is_usual_hub(&record),
        opened: record.hub_folder.as_deref().and_then(hub::opened),
    };
    if json {
        let mut said = said.json();
        said["applied"] = true.into();
        said["foreground"] = true.into();
        print_json(&said);
    } else {
        print!("{}", said.text());
        println!("\nControl-C stops it. tether lend remove deletes what it set up.");
    }
    match running.wait(world.say) {
        Ok(true) => Ok(exit::OK),
        Ok(false) => Err(failed(
            "Some devices are left. tether lend remove deletes them.",
        )),
        Err(error) => Err(failed(error)),
    }
}

/// What a person reads before saying yes.
fn proposal(
    world: &World,
    facts: &Facts,
    plan: &Plan,
    hub: &Hub,
    again: bool,
    foreground: bool,
) -> String {
    let home = &world.context.home.home;
    let mut lines = vec![
        if again {
            "This Mac lends devices already. It would lend these from now on:".to_owned()
        } else {
            "This Mac can lend devices to you, your agents and your team:".to_owned()
        },
        String::new(),
    ];
    lines.extend((plan::systems(facts, plan).into_iter()).map(|system| format!("  {system}")));
    lines.push(String::new());
    lines.push(plan::reason(facts, plan));
    if let Some(free) = facts.free_disk_gb {
        lines.push(format!(
            "{free:.0} GB of the disk are free. No device is made below {:.0} GB.",
            plan::FREE_DISK_GB
        ));
    }
    lines.push(
        "A device is made when somebody asks for it and deleted when it comes back. Your own simulators, emulators and phones are never listed, lent, changed or deleted.".into(),
    );
    lines.push(match hub {
        Hub::There { origin, .. } => format!(
            "The hub at {origin} hands them out, to everyone whose token may use this Mac there."
        ),
        Hub::Here { .. } if hub::look(&world.hub_folder) == Ok(hub::Standing::Nothing) => format!(
            "A hub on this Mac hands them out. Only programs on this Mac reach it. It is kept in {}.",
            files::shown(&world.hub_folder, home)
        ),
        Hub::Here { .. } => format!(
            "The hub on this Mac in {} hands them out.",
            files::shown(&world.hub_folder, home)
        ),
    });
    lines.push(format!(
        "The devices are kept in {}.",
        files::shown(&world.folder.0, home)
    ));
    lines.push(if plan.installs {
        "Borrowers may install apps. An app in an iOS simulator runs as you and can read your files, so lend only to people you trust with this Mac.".into()
    } else {
        "Borrowers cannot install apps, since an app in an iOS simulator runs as you and can read your files. --allow-installs lets them.".into()
    });
    if plan.lends_ios() {
        lines.push("Safari on a lent iPhone or iPad opens what this Mac serves on localhost, such as a development server. Lend them only to people who may see that.".into());
    }
    if !foreground {
        lines.push("It starts when you log in.".into());
    }
    if again {
        lines.push("Devices that are held now get up to 10 minutes to come back first.".into());
    }
    if !plan.notes.is_empty() {
        lines.push(String::new());
        lines.extend(plan.notes.iter().map(|note| format!("Note: {note}")));
    }
    lines.join("\n") + "\n"
}

fn planned_json(facts: &Facts, plan: &Plan) -> Value {
    let platforms = [("ios", plan.lends_ios()), ("android", plan.lends_android())];
    let lent = platforms.iter().filter(|(_, lent)| *lent);
    let platforms: Vec<_> = lent.map(|(platform, _)| *platform).collect();
    json!({
        "devices": plan.room.total,
        "platforms": platforms,
        "systems": plan::systems(facts, plan),
        "allowInstalls": plan.installs,
        "notes": plan.notes,
    })
}

/// What there is to say once it lends.
struct Said<'a> {
    facts: &'a Facts,
    plan: &'a Plan,
    record: &'a Record,
    checked: &'a Checked,
    /// Whether commands on this Mac ask this hub without `--hub`.
    usual: bool,
    /// Where other computers reach the hub of this Mac.
    opened: Option<String>,
}

impl Said<'_> {
    fn hub_option(&self) -> String {
        if self.usual {
            String::new()
        } else {
            format!(" --hub {}", self.record.hub)
        }
    }

    /// The line that borrows a device this Mac has.
    fn borrow(&self) -> String {
        let name = example(self.checked.catalog.as_deref(), self.facts, self.plan);
        format!("tether borrow \"{name}\"{}", self.hub_option())
    }

    fn agent(&self) -> String {
        format!("{AGENT_COMMAND}{}", self.hub_option())
    }

    /// How another computer borrows from this hub.
    fn elsewhere(&self) -> String {
        let login = |origin: &str| {
            format!(
                "tether-fleet login {origin}, with a device token of the hub in TETHER_HUB_API_TOKEN"
            )
        };
        if self.record.hub_folder.is_none() {
            return login(&self.record.hub);
        }
        match &self.opened {
            Some(origin) => login(origin),
            None => "first give this hub a password and an address with tether hub init, then run tether lend again. It says what to run there".into(),
        }
    }

    fn text(&self) -> String {
        let mut text = format!("This Mac lends {}.\n", devices(self.plan.room.total));
        if let Some(short) = self.checked.short {
            text += &format!("{short}\n");
        }
        for note in &self.plan.notes {
            text += &format!("Note: {note}\n");
        }
        if self.checked.catalog.is_none() {
            text += "This Mac has no token of the hub, so whether it lists the devices was not checked. Give yours in TETHER_HUB_API_TOKEN to borrow here.\n";
        }
        text += &format!(
            "\nBorrow one here:       {}\nGive it back:          tether return\nLet an agent borrow:   {}\nFrom another computer: {}.\n\nSee what is lent with tether lend status. End it with tether lend stop, or tether lend remove to delete it all.\n",
            self.borrow(),
            self.agent(),
            self.elsewhere()
        );
        text
    }

    fn json(&self) -> Value {
        let mut said = planned_json(self.facts, self.plan);
        said["hub"] = self.record.hub.clone().into();
        said["open"] = self.checked.open.into();
        said["reason"] = self.checked.short.into();
        said["listed"] = json!(self.checked.catalog.as_ref().map(Vec::len));
        said["borrowCommand"] = self.borrow().into();
        said["agentCommand"] = self.agent().into();
        said
    }
}

/// A device to show the borrow command with: an iPhone on the newest system, else whatever there
/// is. The hub's own list counts where it was read.
fn example(catalog: Option<&[Value]>, facts: &Facts, plan: &Plan) -> String {
    let version = |row: &Value| -> Vec<u32> {
        (row["osVersion"].as_str().unwrap_or_default().split('.'))
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    let listed = catalog.unwrap_or_default();
    let phone =
        |row: &&Value| (row["name"].as_str()).is_some_and(|name| name.starts_with("iPhone"));
    // The last of the newest: `max_by_key` keeps it.
    let row = (listed.iter().filter(phone).max_by_key(|row| version(row)))
        .or_else(|| listed.iter().max_by_key(|row| version(row)));
    if let Some(name) = row.and_then(|row| row["name"].as_str()) {
        return name.to_owned();
    }
    let newest = (facts.simulators.iter().flatten().last()).filter(|_| plan.lends_ios());
    newest
        .and_then(|(_, models)| {
            (models.iter().find(|name| name.starts_with("iPhone"))).or_else(|| models.first())
        })
        .cloned()
        .unwrap_or_else(|| "Pixel 9".into())
}

/// `tether lend status`.
fn status(world: &World, json: bool) -> Result<i32, Failure> {
    let Some(record) = world.record().map_err(failed)? else {
        if json {
            print_json(&json!({"lending": false}));
        } else {
            println!("This Mac lends nothing. tether lend sets it up.");
        }
        return Ok(exit::OK);
    };
    let service = world.own_workers().map_err(failed)?;
    let workers = world.worker_status().unwrap_or_default();
    let running = workers["running"] == true;
    let hub = record
        .hub_folder
        .as_deref()
        .map(|folder| (world.hub_status)(folder));
    let hub_answers = hub.as_ref().map(Option::is_some);
    let waiting = (hub.flatten()).and_then(|hub| hub["booking_states"]["waiting"].as_u64());
    let total = workers["limits"]["total"].as_u64().unwrap_or(0);
    let held = setup::held(&workers);
    let open = setup::usable(&workers).saturating_sub(held);
    let reason = if !running {
        Some(if service.state == State::NotInstalled {
            "It is stopped. tether lend starts it again."
        } else {
            "Its workers do not run. tether service logs workers shows why."
        })
    } else if hub_answers == Some(false) {
        Some("The hub on this Mac does not answer. tether service status hub shows why.")
    } else {
        setup::short(&workers)
    };
    if json {
        print_json(&json!({
            "lending": running,
            "hub": record.hub,
            "hubAnswers": hub_answers,
            "service": service.state.word(),
            "devices": total,
            "held": held,
            "open": open,
            "waiting": waiting,
            "reason": reason,
        }));
    } else {
        let mut text = format!(
            "This Mac {} {} through the hub at {}.\n",
            if running {
                "lends"
            } else {
                "is set up to lend"
            },
            devices(u8::try_from(total).unwrap_or(plan::MOST)),
            record.hub
        );
        if running {
            text += &format!("Held: {held}. Open: {open}.");
            if let Some(waiting) = waiting {
                text += &format!(" Requests that wait: {waiting}.");
            }
            text += "\n";
        }
        if let Some(reason) = reason {
            text += &format!("{reason}\n");
        }
        print!("{text}");
    }
    let stopped = !running && service.state == State::NotInstalled;
    Ok(if stopped || (running && hub_answers != Some(false)) {
        exit::OK
    } else {
        exit::FAILED
    })
}

const IN_TERMINAL: &str =
    "tether lend --foreground runs in a terminal. Stop it there with Control-C.";

/// `tether lend stop`.
fn stop(world: &World, json: bool) -> Result<i32, Failure> {
    let lends = world.record().map_err(failed)?.is_some();
    if lends && world.runs_in_a_terminal().map_err(failed)? {
        return Err(failed(IN_TERMINAL));
    }
    let stopped = lends && world.stop_workers().map_err(failed)?;
    if json {
        print_json(&json!({"lending": false, "stopped": stopped}));
    } else if stopped {
        println!(
            "Stopped. This Mac lends nothing now, also after the next login. tether lend starts it again."
        );
    } else {
        println!("This Mac lends nothing now.");
    }
    Ok(exit::OK)
}

/// `tether lend remove`.
fn remove(world: &World, yes: bool, json: bool) -> Result<i32, Failure> {
    let Some(mut record) = world.record().map_err(failed)? else {
        if json {
            print_json(&json!({"lending": false, "removed": false}));
        } else {
            println!("This Mac lends nothing; there is nothing to remove.");
        }
        return Ok(exit::OK);
    };
    if world.runs_in_a_terminal().map_err(failed)? {
        return Err(failed(IN_TERMINAL));
    }
    if !yes {
        let folder = files::shown(&world.folder.0, &world.context.home.home);
        let text = format!(
            "This ends the lending and deletes the devices it made with everything on them, its workers and tokens, and {folder}.\nDevices that are held now get up to 10 minutes to come back first. A hub that anybody else uses stays, and so do your own simulators and emulators.\n"
        );
        match if json {
            None
        } else {
            terminal::confirm(&text, "Remove it? [y/N] ")
        } {
            Some(true) => {}
            Some(false) => {
                println!("Nothing was changed.");
                return Ok(exit::OK);
            }
            None => {
                return Err(Failure::new(
                    exit::USAGE,
                    "Nothing was changed: nobody is at a terminal to say yes. Run it again with --yes.",
                ));
            }
        }
    }
    let kept = world.take_down(&mut record).map_err(failed)?;
    if json {
        print_json(&json!({"lending": false, "removed": true, "kept": kept}));
    } else {
        println!("Removed. This Mac lends nothing now.");
        for sentence in kept {
            println!("{sentence}");
        }
    }
    Ok(exit::OK)
}
