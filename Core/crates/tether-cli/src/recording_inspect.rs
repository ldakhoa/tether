//! Dispatch offline inspection before opening a connection to the app.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const HELPER: &str = "tether-recording-inspect";

pub(crate) fn run(args: &[String]) -> Option<i32> {
    let (leading_json, args) = match args {
        [flag, rest @ ..] if flag == "--json" => (true, rest),
        _ => (false, args),
    };
    let [record, action, ..] = args else {
        return None;
    };
    if record != "record" || !matches!(action.as_str(), "frame" | "diff" | "changes") {
        return None;
    }
    Some(
        match helper().and_then(|path| {
            let mut command = Command::new(path);
            command.args(&args[1..]);
            if leading_json {
                command.arg("--json");
            }
            command.status().map_err(|error| error.to_string())
        }) {
            Ok(status) => status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)),
            Err(error) => {
                eprintln!("tether record {action}: {error}");
                1
            }
        },
    )
}

fn helper() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("TETHER_RECORDING_INSPECT") {
        return Ok(path.into());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let siblings = executable.parent().into_iter().flat_map(|dir| {
        [
            dir.join(HELPER),
            dir.join("../Helpers").join(HELPER),
            dir.join("Contents/Helpers").join(HELPER),
        ]
    });
    let path = std::env::var_os("PATH").unwrap_or_default();
    let in_path = std::env::split_paths(&path).map(|dir| dir.join(HELPER));
    let cwd = std::env::current_dir().ok();
    let dev = cwd
        .iter()
        .map(PathBuf::as_path)
        .chain(executable.parent())
        .flat_map(Path::ancestors)
        .flat_map(|root| {
            [
                "Packages/TetherRecording/.build/release",
                ".build/packages/debug",
                "Packages/TetherRecording/.build/debug",
            ]
            .map(|folder| root.join(folder).join(HELPER))
        });
    siblings
        .chain(in_path)
        .chain(dev)
        .find(|path| {
            path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
        .ok_or_else(|| {
            format!("Could not find {HELPER}. Set TETHER_RECORDING_INSPECT to its path.")
        })
}
