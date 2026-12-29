//! `tether-fleet service …`: the workers of this machine as a service. `tether service … workers`
//! does the same on a Mac; a Linux machine that serves Android has this program alone.

use std::path::{Path, PathBuf};

use tether_service::command::{self as service, Prepared, Problem, Situation, exit};
use tether_service::{Identity, Kind, workers};

use crate::workers::config::WorkersFile;
use crate::workers::supervisor_running;

pub const PROGRAM: &str = "tether-fleet service";
const ONLY: Option<Kind> = Some(Kind::Workers);
const EXAMPLE: &str = "tether-fleet service availability --example [--json]
  Show offline Mac login and rollback examples. Checks and changes nothing on this machine.";

/// Runs the words after `service` and returns the exit status.
pub fn run(words: &[String]) -> i32 {
    if words.is_empty()
        || words
            .iter()
            .any(|word| matches!(word.as_str(), "--help" | "-h" | "help"))
    {
        print!("{}", service::usage(PROGRAM, ONLY));
        println!("\n{EXAMPLE}");
        return exit::OK;
    }
    // Deliberately separate from all service operations, including status and unit printing.
    if words[0] == "availability" {
        let as_json = match &words[1..] {
            [example] if example == "--example" => false,
            [example, output] if example == "--example" && output == "--json" => true,
            _ => {
                eprintln!("Usage: {EXAMPLE}");
                return exit::USAGE;
            }
        };
        println!(
            "{}",
            tether_service::availability::mac_examples(as_json).trim_end()
        );
        return exit::OK;
    }
    let request = match service::parse(words, ONLY) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("{message}\n\n{}", service::usage(PROGRAM, ONLY));
            return exit::USAGE;
        }
    };
    service::run(
        &request,
        &prepare_here,
        identity(),
        PROGRAM,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}

fn identity() -> Option<Identity> {
    std::env::current_exe()
        .ok()
        .map(|executable| Identity::for_program(&executable, |name| std::env::var(name).ok()))
}

fn prepare_here(
    kind: Kind,
    options: &[String],
    situation: &Situation,
) -> Result<Prepared<'static>, Problem> {
    if kind != Kind::Workers {
        return Err(Problem::Failed("This command runs only workers.".into()));
    }
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    prepare(workers::this_program()?, options, situation, &home)
}

/// Check what can be checked before consuming a join link or starting a worker.
pub fn check_updates() -> Result<(), String> {
    use tether_update::package::{Package, in_container};
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set.")?;
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    if in_container() {
        return Err("Update the container by replacing its image.".into());
    }
    Package::linux(&program, &home).map(drop).map_err(|_| {
        "For updates from the hub, install the Linux release at ~/.local/bin/tether-fleet as the user of the service, with curl in /usr/bin.".to_owned()
    })
}

/// Called by the supervisor for an administrator's request, or by a person at this machine.
pub fn update(words: &[String]) -> i32 {
    tether_update::command::run_fleet(words, identity(), &prepare_here)
}

/// The checks `worker run` makes of its file, before there is a unit that would fail with them.
pub fn prepare(
    program: PathBuf,
    options: &[String],
    situation: &Situation,
    home: &Path,
) -> Result<Prepared<'static>, Problem> {
    let (path, rest) = workers::file(options, home, "tether-fleet service install")?;
    if let Some(word) = rest.iter().find(|word| *word != "--json") {
        return Err(Problem::Usage(format!(
            "tether-fleet worker run takes no option {word}."
        )));
    }
    let mut prepared = workers::prepared(program, &path, rest, situation)?;
    if situation.system {
        return Ok(prepared);
    }
    let file = WorkersFile::load(&path).map_err(Problem::Failed)?;
    // The supervisor of the service itself is no conflict: an update and a restart replace it.
    if situation.running.is_empty() {
        prepared.occupied = Box::new(move || {
            supervisor_running(&file).then(|| {
                "another supervisor runs for this pool, likely one started in a terminal. Stop it first; it drains its workers.".to_owned()
            })
        });
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    fn check(options: &str, situation: &Situation) -> Result<Prepared<'static>, Problem> {
        let program = "/usr/local/bin/tether-fleet".into();
        prepare(program, &words(options), situation, Path::new("/"))
    }

    fn message(result: Result<Prepared<'static>, Problem>) -> String {
        match result {
            Ok(prepared) => panic!("expected a refusal, got {:?}", prepared.arguments),
            Err(problem) => problem.message().to_owned(),
        }
    }

    #[test]
    fn updates_are_local_and_take_no_download_address_or_hub_backup() {
        let given = crate::Given::default();
        let command = |text: &str| crate::run(&words(text), &given, &given, None);
        assert_eq!(command("update --help").unwrap(), exit::OK);
        assert_eq!(
            command("update --version https://example.com").unwrap(),
            exit::USAGE
        );
        assert_eq!(command("update --backup /tmp").unwrap(), exit::USAGE);
        assert!(command("--hub https://example.com update --check").is_err());
    }

    #[test]
    fn a_service_starts_only_with_a_workers_file_that_worker_run_would_take() {
        let here = Situation::default();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("workers.json");
        let given = path.to_str().unwrap().to_owned();
        assert!(message(check("", &here)).contains("tether-fleet service install <workers.json>"));
        assert!(message(check(&given, &here)).contains("There is no workers file"));
        let body = serde_json::json!({"version": 1, "hub": "https://hub.example.com",
            "pool": folder.path().join("pool"), "state": folder.path().join("state"),
            "tokens": folder.path().join("tokens"),
            "targets": [{"baseline": "pixel@1", "ready": 1}]});
        std::fs::write(&path, body.to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(message(check(&given, &here)).contains("mode 0600"));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut prepared = check(&given, &here).ok().unwrap();
        assert_eq!(prepared.arguments, ["worker", "run", given.as_str()]);
        assert_eq!((prepared.occupied)(), None);
        let refused = message(check(&format!("{given} --listen 1"), &here));
        assert!(refused.contains("takes no option --listen"), "{refused}");
    }

    #[test]
    fn a_unit_for_another_machine_reads_no_file_of_this_one() {
        let elsewhere = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        let prepared = check("/var/lib/tether-fleet/workers.json", &elsewhere);
        assert_eq!(
            prepared.ok().unwrap().arguments[2],
            "/var/lib/tether-fleet/workers.json"
        );
    }
}
