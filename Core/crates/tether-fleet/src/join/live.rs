//! [`super::World`] on this machine: its person, its service manager and `tether-fleet worker`.

use std::path::{Path, PathBuf};

use serde_json::Value;
use tether_fleet_client::menu::{self, Menu};
use tether_fleet_client::{joining, tty};
use tether_service::command::{self as service, Situation};
use tether_service::manager::{Live, System};
use tether_service::ops::{self, Context, State};
use tether_service::{Home, Identity, Kind, Platform, workers};

use super::{Failure, Folder, Person, Request, Service, World, failed};
use crate::workers as fleet_workers;

pub fn run(request: &Request) -> Result<i32, Failure> {
    if cfg!(target_os = "macos") {
        return Err(failed(
            "tether-fleet join is for Linux, and for Windows through WSL 2. A Mac joins with tether join and the same link.",
        ));
    }
    let variable = |name: &str| std::env::var(name).ok();
    tether_service::refuse_root(variable, "tether-fleet join").map_err(failed)?;
    let home = Home::from_environment(variable)
        .ok_or_else(|| failed("HOME is not set to an absolute folder."))?;
    let program = workers::this_program().map_err(failed)?;
    let sdk = crate::android::Sdk::locate();
    let user_home = home.home.clone();
    let world = World {
        folder: Folder::of(&home),
        checks: &|| sdk.serve_checks(&user_home),
        images: (sdk.phone_images().into_iter())
            .filter(|image| super::level(image).parse::<u32>().is_ok())
            .collect(),
        memory_gb: fleet_workers::memory_gb(&user_home),
        exchange: &|link| joining::exchange(link, "docs/fleet-disposable-workers.md has the steps"),
        person: &AtTerminal,
        check_updates: &crate::service::check_updates,
        service: &Systemd {
            context: Context {
                platform: Platform::current(),
                identity: Identity::for_program(&program, variable),
                system: &Live,
                user: tether_service::user_name(variable),
                command: crate::service::PROGRAM.into(),
                home,
            },
        },
        worker: &|words| worker(&program, words),
        empty: &|joined| {
            Ok(serde_json::json!(
                joined.empty(&fleet_workers::recover::System)?
            ))
        },
        run_here: &fleet_workers::run_here,
        pause: &std::thread::sleep,
    };
    world.run(request)
}

/// Runs `tether-fleet worker <words> --json`.
fn worker(program: &Path, words: &[&str]) -> Result<(bool, Value), String> {
    let output = std::process::Command::new(program)
        .arg("worker")
        .args(words)
        .arg("--json")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("Could not run {}: {error}", program.display()))?;
    match serde_json::from_slice(&output.stdout) {
        Ok(said) => Ok((output.status.success(), said)),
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

struct AtTerminal;

impl Person for AtTerminal {
    fn here(&self) -> bool {
        menu::available()
    }

    fn link(&self) -> Option<String> {
        tty::line(
            "To add this machine, an administrator opens Settings ▸ Hub on the fleet page and chooses Add computer.\nPaste the link or the command shown there: ",
        )
    }

    fn choose(&self, menu: Menu) -> Result<Option<Menu>, String> {
        menu::ask(menu)
    }

    fn confirm(&self, question: &str) -> Option<bool> {
        let answer = tty::line(question)?.to_lowercase();
        Some(matches!(answer.as_str(), "y" | "yes"))
    }
}

/// The user's service of `tether-fleet service`.
struct Systemd<'a> {
    context: Context<'a>,
}

impl Systemd<'_> {
    fn entry(&self) -> ops::Entry {
        ops::entry(
            &self.context,
            &tether_service::Service::new(Kind::Workers, None),
        )
    }

    /// Runs `tether-fleet service <words>`. What it prints is kept for the failure.
    fn run(&self, words: &[&str]) -> Result<(), String> {
        let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        let request = service::parse(&words, Some(Kind::Workers))?;
        let home = &self.context.home.home;
        let prepare = |_: Kind, options: &[String], situation: &Situation| {
            crate::service::prepare(workers::this_program()?, options, situation, home)
        };
        // Neither the hub nor a token of this shell is the workers' own.
        let ours = |name: &str| !name.starts_with("TETHER_HUB_");
        let names: Vec<String> = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .filter(|name| ours(name))
            .collect();
        let variable = |name: &str| ours(name).then(|| std::env::var(name).ok()).flatten();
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
            "The service of this machine's workers did not come up.".to_owned()
        } else {
            said
        })
    }
}

impl Service for Systemd<'_> {
    fn missing(&self) -> Option<String> {
        (!Live.machine().systemd).then(|| ops::no_systemd(&self.context))
    }

    fn installed(&self) -> Option<(PathBuf, bool)> {
        let entry = self.entry();
        let options = service::own_options(Kind::Workers, &entry.installed?.arguments);
        Some((options.first()?.into(), entry.state == State::Running))
    }

    fn install(&self, workers: &Path) -> Result<Vec<String>, String> {
        self.run(&["install", tether_service::files::text(workers)?])?;
        Ok(ops::platform_notes(&self.context))
    }

    fn remove(&self) -> Result<(), String> {
        self.run(&["remove"])
    }
}
