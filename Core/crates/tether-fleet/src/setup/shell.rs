use std::env;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

use crate::network;

fn profile() -> Option<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME")?);
    let shell = PathBuf::from(env::var_os("SHELL")?);
    let name = match shell.file_name()?.to_str()? {
        "bash" => ".bashrc",
        "zsh" if env::var_os("ZDOTDIR").is_none() => ".zshrc",
        _ => return None,
    };
    home.is_absolute().then(|| home.join(name))
}

fn exports(root: &Path) -> Option<String> {
    let path = root.to_str()?;
    if !root.is_absolute()
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" /_-+.".contains(&byte))
    {
        return None;
    }
    Some(format!(
        "export ANDROID_HOME='{path}'\nexport PATH=\"$PATH:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$ANDROID_HOME/cmdline-tools/latest/bin\"\n"
    ))
}

fn append(profile: &Path, lines: &str) -> io::Result<()> {
    let flags = OFlags::RDWR
        | OFlags::APPEND
        | OFlags::CREATE
        | OFlags::CLOEXEC
        | OFlags::NOFOLLOW
        | OFlags::NONBLOCK;
    let mut file = File::from(open(profile, flags, Mode::RUSR | Mode::WUSR)?);
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
        || meta.len() > 1024 * 1024
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut text = String::new();
    Read::by_ref(&mut file)
        .take(meta.len() + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 != meta.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if text.ends_with(lines) {
        return Ok(());
    }
    if text.contains("ANDROID_HOME")
        || text.contains("ANDROID_SDK_ROOT")
        || text.trim_end().ends_with('\\')
    {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    file.write_all(format!("\n{lines}").as_bytes())?;
    file.sync_all()
}

pub(super) fn offer(root: &Path) {
    let paths = env::var_os("PATH").unwrap_or_default();
    if env::var_os("ANDROID_HOME").as_deref() == Some(root.as_os_str())
        && ["platform-tools", "emulator", "cmdline-tools/latest/bin"]
            .iter()
            .all(|name| env::split_paths(&paths).any(|path| path == root.join(name)))
    {
        return;
    }
    println!(
        "Optional: set ANDROID_HOME to the SDK and add platform-tools, emulator and cmdline-tools/latest/bin to PATH."
    );
    if !network::local_terminal() {
        return;
    }
    let (Some(profile), Some(lines)) = (profile(), exports(root)) else {
        return;
    };
    println!("{profile:?}:\n{lines}");
    if super::confirm("Append these exports for new shells?") {
        if append(&profile, &lines).is_ok() {
            println!("Open a new terminal to use the SDK settings.");
        } else {
            println!(
                "Check your shell settings manually. Setup won't replace existing Android exports."
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn only_literal_absolute_sdk_paths_can_be_written() {
        for input in [
            "relative",
            "/sdk:other",
            "/sdk\nmalformed",
            "/sdk'",
            "/sdk$(id)",
            "/sdk`id`",
            "/sdk\\",
        ] {
            assert!(exports(Path::new(input)).is_none());
        }
        assert!(
            exports(Path::new("/Android SDK"))
                .unwrap()
                .contains("ANDROID_HOME='/Android SDK'")
        );
    }

    #[test]
    fn preserves_profile_rejects_links_and_does_not_duplicate_settings() {
        let home = tempfile::tempdir().unwrap();
        let profile = home.path().join(".zshrc");
        let link = home.path().join(".bashrc");
        let lines = exports(Path::new("/Android SDK")).unwrap();
        fs::write(&profile, "export EXISTING=yes").unwrap();
        // Exercise both permission cases regardless of the runner's umask.
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o660)).unwrap();
        assert_eq!(
            append(&profile, &lines).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&profile, &link).unwrap();
        assert!(append(&link, &lines).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&profile, &link).unwrap();
        assert!(append(&link, &lines).is_err());
        fs::remove_file(&link).unwrap();
        append(&profile, &lines).unwrap();
        append(&profile, &lines).unwrap();
        assert!(append(&profile, &exports(Path::new("/OtherSDK")).unwrap()).is_err());
        assert_eq!(
            fs::read_to_string(&profile).unwrap(),
            format!("export EXISTING=yes\n{lines}")
        );
    }
}
