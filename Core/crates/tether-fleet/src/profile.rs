use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::PathBuf;

use rustix::fs::{Mode, OFlags, open};
use tempfile::NamedTempFile;

const MISSING: &str = "set TETHER_HUB_URL, pass --hub <origin>, or run tether-fleet login <origin>";
const INVALID: &str = "invalid or unsafe fleet profile; run tether-fleet login <origin>";

fn path() -> Result<PathBuf, String> {
    let folder = env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .filter(|folder| folder.is_absolute())
        .ok_or("set HOME or XDG_CONFIG_HOME to an absolute directory")?;
    Ok(folder.join("tether").join("fleet-origin"))
}

pub fn origin(explicit: Option<&str>) -> Result<String, String> {
    if let Some(origin) = explicit {
        return Ok(origin.to_owned());
    }
    if let Some(value) = env::var_os("TETHER_HUB_URL") {
        return value
            .into_string()
            .map_err(|_| "invalid TETHER_HUB_URL".into());
    }
    let file = File::from(
        open(
            path()?,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| {
            if error == rustix::io::Errno::NOENT {
                MISSING
            } else {
                INVALID
            }
        })?,
    );
    let info = file.metadata().map_err(|_| INVALID)?;
    if !info.is_file()
        || info.uid() != rustix::process::geteuid().as_raw()
        || info.mode() & 0o077 != 0
    {
        return Err(INVALID.into());
    }
    let mut origin = String::new();
    file.take(4097)
        .read_to_string(&mut origin)
        .map_err(|_| INVALID)?;
    if origin.is_empty() || origin.len() > 4096 {
        return Err(INVALID.into());
    }
    Ok(origin)
}

pub fn save(origin: &str) -> Result<(), String> {
    let path = path()?;
    let folder = path.parent().unwrap();
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|_| "cannot create fleet profile directory")?;
    let info = fs::symlink_metadata(folder).map_err(|_| INVALID)?;
    if !info.is_dir()
        || info.uid() != rustix::process::geteuid().as_raw()
        || info.mode() & 0o022 != 0
    {
        return Err(INVALID.into());
    }
    let mut file = NamedTempFile::new_in(folder).map_err(|_| "cannot create fleet profile")?;
    file.write_all(origin.as_bytes())
        .map_err(|_| "cannot write fleet profile")?;
    file.persist(path)
        .map_err(|_| "cannot save fleet profile")?;
    Ok(())
}

pub fn forget() -> Result<(), String> {
    match fs::remove_file(path()?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("cannot remove fleet profile".into()),
    }
}
