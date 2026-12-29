use std::env;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

use crate::network;

const MAX_PROFILE: u64 = 1024 * 1024;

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

fn backup(profile: &Path) -> PathBuf {
    let mut path = profile.as_os_str().to_owned();
    path.push(".tether-backup");
    path.into()
}

fn append(profile: &Path, lines: &str) -> io::Result<()> {
    let flags = OFlags::RDWR
        | OFlags::APPEND
        | OFlags::CREATE
        | OFlags::CLOEXEC
        | OFlags::NOFOLLOW
        | OFlags::NONBLOCK;
    let file = File::from(open(profile, flags, Mode::RUSR | Mode::WUSR)?);
    append_once(profile, file, lines)
}

fn append_once(profile: &Path, mut file: File, lines: &str) -> io::Result<()> {
    flock(&file, FlockOperation::NonBlockingLockExclusive)?;
    let result = append_locked(profile, &mut file, lines);
    // A child forked by another thread can still have this descriptor until exec.
    // Closing our copy alone would leave the profile locked in the meantime.
    flock(&file, FlockOperation::Unlock)?;
    result
}

fn read_profile(file: &mut File) -> io::Result<String> {
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
        || meta.len() > MAX_PROFILE
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut text = String::new();
    Read::by_ref(file)
        .take(meta.len() + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 != meta.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

fn append_locked(profile: &Path, file: &mut File, lines: &str) -> io::Result<()> {
    let text = read_profile(file)?;
    if text.ends_with(lines) {
        return Ok(());
    }
    if text.contains("ANDROID_HOME")
        || text.contains("ANDROID_SDK_ROOT")
        || text.trim_end().ends_with('\\')
    {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let suffix = format!("\n{lines}");
    if (text.len() + suffix.len()) as u64 > MAX_PROFILE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !text.is_empty() {
        // The profile may include private settings. Publish a complete, owner-only
        // copy before appending, without replacing an earlier backup or a link.
        let folder = profile.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut saved = tempfile::NamedTempFile::new_in(folder)?;
        saved.write_all(text.as_bytes())?;
        saved.as_file().sync_all()?;
        saved
            .persist_noclobber(backup(profile))
            .map_err(|e| e.error)?;
    }
    if let Err(error) = file
        .write_all(suffix.as_bytes())
        .and_then(|_| file.sync_all())
    {
        undo_append(file, &text, &suffix)?;
        return Err(error);
    }
    Ok(())
}

/// A failed write may have appended just part of the exports. Leave another
/// editor's changes alone, even if that editor did not take the file lock.
fn undo_append(file: &mut File, before: &str, suffix: &str) -> io::Result<()> {
    file.rewind()?;
    let current = read_profile(file)?;
    if let Some(added) = current.strip_prefix(before)
        && !added.is_empty()
        && suffix.starts_with(added)
    {
        file.set_len(before.len() as u64)?;
        file.sync_all()?;
    }
    Ok(())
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
    // The current shell need not have loaded the exports from a previous setup.
    // Recheck the file under the write lock after approval.
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if let Ok(file) = open(&profile, flags, Mode::empty())
        && let Ok(text) = read_profile(&mut File::from(file))
        && text.ends_with(&lines)
    {
        println!("The exports are already in {profile:?}. Open a new terminal to use them.");
        return;
    }
    println!("{profile:?}:\n{lines}");
    println!(
        "Setup first backs up any existing settings to {:?}. It never replaces a backup.",
        backup(&profile)
    );
    if super::confirm("Append these exports for new shells?") {
        if append(&profile, &lines).is_ok() {
            println!("Open a new terminal to use the SDK settings.");
        } else {
            println!(
                "Check your shell settings manually. Setup cannot safely save a backup or append to this profile."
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
    fn a_copy_of_the_descriptor_does_not_hold_the_lock_on_success_or_refusal() {
        let home = tempfile::tempdir().unwrap();
        let profile = home.path().join(".zshrc");
        let file = File::options()
            .read(true)
            .append(true)
            .create_new(true)
            .open(&profile)
            .unwrap();
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .unwrap();
        let lines = exports(Path::new("/Android")).unwrap();
        append_once(&profile, file.try_clone().unwrap(), &lines).unwrap();
        append(&profile, &lines).unwrap();
        // A fresh open starts at the beginning. A duplicate shares the old offset.
        let file = File::options()
            .read(true)
            .append(true)
            .open(&profile)
            .unwrap();
        let conflict = exports(Path::new("/Other")).unwrap();
        let error = append_once(&profile, file.try_clone().unwrap(), &conflict).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        append(&profile, &lines).unwrap();

        flock(&file, FlockOperation::NonBlockingLockExclusive).unwrap();
        let error = append(&profile, &lines).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(fs::read_to_string(&profile).unwrap(), format!("\n{lines}"));
    }

    #[test]
    fn a_failed_append_rolls_back_only_its_own_bytes() {
        let mut saved = tempfile::NamedTempFile::new().unwrap();
        let file = saved.as_file_mut();
        let before = "export ORIGINAL=1";
        let suffix = "\nexport ANDROID_HOME=/sdk\n";
        file.write_all(before.as_bytes()).unwrap();
        file.write_all(&suffix.as_bytes()[..6]).unwrap();
        undo_append(file, before, suffix).unwrap();
        file.rewind().unwrap();
        assert_eq!(read_profile(file).unwrap(), before);
        file.write_all(b"\nexport OTHER=1").unwrap();
        undo_append(file, before, suffix).unwrap();
        file.rewind().unwrap();
        assert_eq!(
            read_profile(file).unwrap(),
            format!("{before}\nexport OTHER=1")
        );
    }

    #[test]
    fn a_backup_conflict_preserves_the_original_profile_and_the_other_file() {
        let home = tempfile::tempdir().unwrap();
        let profile = home.path().join(".bashrc");
        let saved = home.path().join(".bashrc.tether-backup");
        let unrelated = home.path().join("other");
        let lines = exports(Path::new("/Android")).unwrap();
        fs::write(&profile, "alias before=old").unwrap();
        fs::write(&unrelated, "keep this").unwrap();
        symlink(&unrelated, &saved).unwrap();
        assert!(append(&profile, &lines).is_err());
        assert_eq!(fs::read_to_string(&unrelated).unwrap(), "keep this");
        fs::remove_file(&saved).unwrap();
        fs::write(&saved, "first backup").unwrap();
        assert!(append(&profile, &lines).is_err());
        assert_eq!(fs::read_to_string(&saved).unwrap(), "first backup");
        assert_eq!(fs::read_to_string(&profile).unwrap(), "alias before=old");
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
        assert!(!backup(&profile).exists());
        symlink(&profile, &link).unwrap();
        assert!(append(&link, &lines).is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&profile, &link).unwrap();
        assert!(append(&link, &lines).is_err());
        fs::remove_file(&link).unwrap();
        append(&profile, &lines).unwrap();
        append(&profile, &lines).unwrap();
        let saved = backup(&profile);
        assert_eq!(fs::read_to_string(&saved).unwrap(), "export EXISTING=yes");
        assert_eq!(fs::metadata(saved).unwrap().mode() & 0o077, 0);
        assert!(append(&profile, &exports(Path::new("/OtherSDK")).unwrap()).is_err());
        assert_eq!(
            fs::read_to_string(&profile).unwrap(),
            format!("export EXISTING=yes\n{lines}")
        );
    }
}
