//! What a Linux machine says of itself that decides whether a service can run on it: whether it is
//! a distribution of the Windows Subsystem for Linux, and whether systemd runs it.
//!
//! Everything is read under a root folder, `/` on a real machine, so that a test can describe a
//! machine in a folder of its own.

use std::path::{Path, PathBuf};

/// The two generations of the Windows Subsystem for Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wsl {
    /// No Linux kernel: Windows answers the system calls. No `/dev/kvm` and no systemd.
    One,
    /// A Linux kernel in a small virtual machine.
    Two,
}

/// How to turn systemd on in a distribution, as the rest of a sentence.
pub const TURN_ON_SYSTEMD: &str = "add the lines [boot] and systemd=true to /etc/wsl.conf, run wsl --shutdown in Windows and open the distribution again";

/// How to make a distribution of WSL 1 one of WSL 2.
pub const TO_WSL_2: &str =
    "In Windows, run wsl --set-version <distribution> 2 (wsl --list --verbose shows the name).";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Machine {
    /// `None` on a machine that is no such distribution.
    pub wsl: Option<Wsl>,
    /// Whether systemd is the first process, the test of `sd_booted(3)`.
    pub systemd: bool,
}

impl Machine {
    pub fn read(root: &Path) -> Self {
        Self {
            wsl: wsl(root),
            systemd: root.join("run/systemd/system").is_dir(),
        }
    }
}

fn wsl(root: &Path) -> Option<Wsl> {
    // A container on such a machine shares its kernel, but Windows' settings are not its own.
    if [".dockerenv", "run/.containerenv"]
        .iter()
        .any(|marker| root.join(marker).exists())
    {
        return None;
    }
    let release = std::fs::read_to_string(root.join("proc/sys/kernel/osrelease")).ok()?;
    let release = release.trim();
    // WSL 1 says `4.4.0-26100-Microsoft`, WSL 2 `6.6.87.2-microsoft-standard-WSL2`.
    if release.ends_with("-Microsoft") {
        Some(Wsl::One)
    } else if release.to_ascii_lowercase().contains("microsoft") {
        Some(Wsl::Two)
    } else {
        None
    }
}

/// Whether `path` is, or would be, on a Windows drive that the distribution shows, such as
/// `/mnt/c`. The mounts say so and not the path, because `/etc/wsl.conf` can move them.
pub fn on_windows_drive(root: &Path, path: &Path) -> bool {
    let Ok(mounts) = std::fs::read_to_string(root.join("proc/mounts")) else {
        return false;
    };
    let path = real(path);
    let mut found = (0, false);
    for line in mounts.lines() {
        let mut fields = line.split(' ');
        let (Some(_), Some(point), Some(kind)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let point = PathBuf::from(point.replace("\\040", " "));
        let depth = point.components().count();
        // The deepest mount holds the path, and of two on one folder the later one.
        if path.starts_with(&point) && depth >= found.0 {
            let windows = kind == "drvfs"
                || (matches!(kind, "9p" | "virtiofs") && line.to_lowercase().contains("drvfs"));
            found = (depth, windows);
        }
    }
    found.1
}

/// `path` without links, also when its last folders do not exist yet.
fn real(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|existing| {
            let real = existing.canonicalize().ok()?;
            Some(match path.strip_prefix(existing) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            })
        })
        .unwrap_or_else(|| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let file = root.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        root
    }

    #[test]
    fn tells_the_two_generations_from_other_machines_and_from_containers() {
        const RELEASE: &str = "proc/sys/kernel/osrelease";
        for (release, wsl) in [
            ("4.4.0-26100-Microsoft\n", Some(Wsl::One)),
            ("6.6.87.2-microsoft-standard-WSL2\n", Some(Wsl::Two)),
            ("4.19.128-microsoft-standard\n", Some(Wsl::Two)),
            ("6.8.0-60-generic\n", None),
        ] {
            let root = machine(&[(RELEASE, release)]);
            let expected = Machine {
                wsl,
                systemd: false,
            };
            assert_eq!(Machine::read(root.path()), expected, "{release}");
        }
        let container = machine(&[
            (RELEASE, "6.6.87.2-microsoft-standard-WSL2\n"),
            (".dockerenv", ""),
        ]);
        assert_eq!(Machine::read(container.path()).wsl, None);
        let booted = machine(&[("run/systemd/system/unit", "")]);
        assert!(Machine::read(booted.path()).systemd);
    }

    #[test]
    fn knows_a_windows_drive_by_its_mount() {
        let root = machine(&[(
            "proc/mounts",
            "/dev/sdd / ext4 rw,relatime 0 0\n\
             none /usr/lib/wsl/drivers 9p ro,aname=drivers;fmask=222 0 0\n\
             C:\\134 /mnt/c 9p rw,noatime,aname=drvfs;path=C:\\;uid=1000 0 0\n\
             D: /windows/My\\040Disk drvfs rw,noatime 0 0\n\
             /dev/sde /mnt/c/linux ext4 rw 0 0\n",
        )]);
        let windows = |path: &str| on_windows_drive(root.path(), Path::new(path));
        assert!(windows("/mnt/c/Users/someone/sdk"));
        assert!(windows("/windows/My Disk/pool"));
        assert!(!windows("/home/someone/sdk"));
        assert!(!windows("/usr/lib/wsl/drivers/x"));
        assert!(!windows("/mnt/c/linux/pool"));
        assert!(!windows("/mnt/cd/pool"));
        assert!(!on_windows_drive(&root.path().join("none"), Path::new("/")));
    }
}
