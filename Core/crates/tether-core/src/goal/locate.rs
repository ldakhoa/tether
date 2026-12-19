//! Finds an agent's command-line program. Tether's server runs in the app or in `tether-daemon`,
//! neither of which has the `PATH` of a login shell, so the folders where installers put these
//! programs are searched first, then whatever `PATH` the process has.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The folders searched before `PATH`: the per-user folder the programs' own installers use,
/// then Homebrew's on Apple silicon and on Intel.
pub fn default_folders(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]
}

/// The program to run: `explicit` when the person named one (it must exist and be executable),
/// otherwise the first executable file with one of `names` in `folders`, then in `path`. A folder
/// earlier in the search wins over a name earlier in `names`.
pub fn find(
    names: &[&str],
    explicit: Option<&Path>,
    folders: &[PathBuf],
    path: Option<&OsStr>,
) -> Result<PathBuf, String> {
    if let Some(explicit) = explicit {
        if !explicit.is_absolute() {
            return Err(format!(
                "the program in the overrides file, {}, is not a full path",
                explicit.display()
            ));
        }
        return if is_executable(explicit) {
            Ok(explicit.to_path_buf())
        } else {
            Err(format!(
                "the program in the overrides file, {}, is not an executable file",
                explicit.display()
            ))
        };
    }
    let from_path = path
        .map(|path| std::env::split_paths(path).collect::<Vec<_>>())
        .unwrap_or_default();
    folders
        .iter()
        .chain(from_path.iter())
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|candidate| is_executable(candidate))
        .ok_or_else(|| {
            let wanted = names
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(" or ");
            format!(
                "{wanted} was not found in {} or on the PATH; name it in the run_goal overrides file",
                folders
                    .iter()
                    .map(|folder| folder.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("tether-locate-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn program(folder: &Path, name: &str, executable: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = folder.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn the_usual_folders_come_before_the_path_and_a_file_that_cannot_run_is_skipped() {
        let first = folder("first");
        let second = folder("second");
        let on_path = folder("path");
        program(&first, "claude", false);
        let wanted = program(&second, "claude", true);
        program(&on_path, "claude", true);
        let path = std::env::join_paths([&on_path]).unwrap();
        let found = find(
            &["claude"],
            None,
            &[first.clone(), second.clone()],
            Some(&path),
        );
        assert_eq!(found, Ok(wanted));
        let from_path = find(&["claude"], None, std::slice::from_ref(&first), Some(&path));
        assert_eq!(from_path, Ok(on_path.join("claude")));
        for f in [first, second, on_path] {
            std::fs::remove_dir_all(f).ok();
        }
    }

    #[test]
    fn a_program_with_two_names_is_found_by_the_first_in_a_folder_and_by_either_across_folders() {
        let first = folder("names-first");
        let second = folder("names-second");
        let old = program(&first, "antigravity", true);
        let current = program(&second, "agy", true);
        program(&second, "antigravity", true);
        let names = ["agy", "antigravity"];
        assert_eq!(
            find(&names, None, &[first.clone(), second.clone()], None),
            Ok(old)
        );
        assert_eq!(
            find(&names, None, std::slice::from_ref(&second), None),
            Ok(current)
        );
        let missing = find(&names, None, &[PathBuf::from("/nonexistent/bin")], None).unwrap_err();
        assert!(
            missing.starts_with("\"agy\" or \"antigravity\" was not found in /nonexistent/bin"),
            "{missing}"
        );
        for f in [first, second] {
            std::fs::remove_dir_all(f).ok();
        }
    }

    #[test]
    fn a_named_program_must_be_a_full_path_to_an_executable_file() {
        let here = folder("named");
        let good = program(&here, "antigravity", true);
        let bad = program(&here, "other", false);
        assert_eq!(find(&["antigravity"], Some(&good), &[], None), Ok(good));
        let not_executable = find(&["antigravity"], Some(&bad), &[], None).unwrap_err();
        assert!(
            not_executable.contains("not an executable file"),
            "{not_executable}"
        );
        let relative = find(
            &["antigravity"],
            Some(Path::new("bin/antigravity")),
            &[],
            None,
        )
        .unwrap_err();
        assert!(relative.contains("not a full path"), "{relative}");
        std::fs::remove_dir_all(here).ok();
    }

    #[test]
    fn a_missing_program_says_where_it_was_looked_for() {
        let error = find(&["codex"], None, &[PathBuf::from("/nonexistent/bin")], None).unwrap_err();
        assert_eq!(
            error,
            "\"codex\" was not found in /nonexistent/bin or on the PATH; name it in the run_goal overrides file"
        );
    }
}
