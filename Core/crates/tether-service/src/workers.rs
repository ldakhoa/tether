//! The disposable workers of a machine as a service: `tether-fleet worker run <workers.json>`.
//! `tether service install workers` and `tether-fleet service install` both use it; the second is
//! the only one on a machine that is not a Mac.

use std::path::{Path, PathBuf};

use crate::command::{self, Prepared, Problem, Situation};
use crate::files;

/// How long the workers must keep running before `install` counts them as up.
const STEADY_POLLS: u32 = 8;

/// The workers file `options` begin with, absolute, and the options after it. `example` is the
/// command to name when there is none.
pub fn file<'a>(
    options: &'a [String],
    home: &Path,
    example: &str,
) -> Result<(PathBuf, &'a [String]), Problem> {
    match options.split_first() {
        Some((file, rest)) if !file.starts_with('-') => Ok((
            files::absolute(file, home, &std::env::current_dir().unwrap_or_default()),
            rest,
        )),
        _ => Err(Problem::Usage(format!(
            "Name the workers file: {example} <workers.json>."
        ))),
    }
}

/// Refuses a workers `file` that is not there. A system unit is for another user and maybe another
/// machine: its file is there, not here.
pub fn present(file: &Path, situation: &Situation) -> Result<(), Problem> {
    if situation.system || file.is_file() {
        return Ok(());
    }
    Err(Problem::Failed(format!(
        "There is no workers file at {}.",
        file.display()
    )))
}

/// What the service runs: `program` is `tether-fleet`, `file` its workers file. The supervisor
/// answers nowhere, so keeping running is its sign of life.
pub fn prepared(
    program: PathBuf,
    file: &Path,
    rest: &[String],
    situation: &Situation,
) -> Result<Prepared<'static>, Problem> {
    present(file, situation)?;
    let mut arguments = vec![
        "worker".to_owned(),
        "run".to_owned(),
        file.to_string_lossy().into_owned(),
    ];
    arguments.extend(rest.iter().cloned());
    let mut polls = 0;
    let ready = move || {
        polls += 1;
        if polls >= STEADY_POLLS {
            Ok(())
        } else {
            Err("it has not kept running for two seconds yet".to_owned())
        }
    };
    Ok(Prepared {
        program,
        arguments,
        what: crate::Kind::Workers.spoken().into(),
        ready: Box::new(ready),
        notes: Vec::new(),
        state: None,
        default_state: None,
        goal: None,
        started_by: None,
        occupied: Box::new(|| None),
    })
}

/// The path of the running program for a unit; see [`command::stable_program`].
pub fn this_program() -> Result<PathBuf, String> {
    let current =
        std::env::current_exe().map_err(|error| format!("Could not find this program: {error}"))?;
    Ok(command::stable_program(
        &current,
        std::env::var("PATH").ok().as_deref(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_comes_first_and_has_to_be_there_unless_the_unit_is_for_elsewhere() {
        let options = ["/srv/workers.json".to_owned(), "--json".to_owned()];
        let (found, rest) = file(&options, Path::new("/home/someone"), "x install").unwrap();
        assert_eq!(found, Path::new("/srv/workers.json"));
        assert_eq!(rest, ["--json"]);
        for wrong in [&[][..], &["--json".to_owned()]] {
            let problem = file(wrong, Path::new("/"), "x install").unwrap_err();
            assert_eq!(
                problem,
                Problem::Usage("Name the workers file: x install <workers.json>.".into())
            );
        }
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("workers.json");
        let here = Situation::default();
        let elsewhere = Situation {
            print_only: true,
            system: true,
            ..Situation::default()
        };
        let program = || PathBuf::from("/usr/local/bin/tether-fleet");
        assert!(prepared(program(), &missing, &[], &here).is_err());
        let unit = prepared(program(), &missing, rest, &elsewhere)
            .ok()
            .unwrap();
        assert_eq!(unit.arguments[..2], ["worker", "run"]);
        assert_eq!(unit.arguments[2], missing.to_string_lossy());
        assert_eq!(unit.arguments[3], "--json");
    }
}
