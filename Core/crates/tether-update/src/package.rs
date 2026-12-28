//! How this copy of Tether was installed, from where it is, and the few commands that update
//! it. A caller adds one value to them, a [`Version`]; everything else is written here.

use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tether_components::Cancel;
use tether_components::run::{Ended, Limits, Patience, query, query_with_timeout, work};
use tether_service::files::current_user;

use crate::state::{Folder, Output};
use crate::{Reason, Version};

mod release;

pub use release::{PUBLIC_KEY, signed_by_release_key};

/// The npm package and the Homebrew formula Tether is published as.
pub const NPM_PACKAGE: &str = "@tether-cli/tether";
pub const FORMULA: &str = "ldakhoa/tether/tether";
const TAP: &str = "ldakhoa/tether";
const NPM_FOLDERS: [&str; 2] = ["@tether-cli", "tether"];

/// How long `brew update` may take to learn about new versions.
const REFRESH_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long an installation may take.
pub const INSTALL_LIMIT: Duration = Duration::from_secs(20 * 60);
const QUERY_BYTES: usize = 1 << 20;

/// Settings of the user's shell a package manager may see: where their files are and how this
/// machine reaches the internet.
pub(crate) const KEPT: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
];

type Variable<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Homebrew,
    Npm,
    Linux,
}

/// An installation a package manager of this user made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub method: Method,
    /// `/opt/homebrew`, or the prefix of npm's global packages.
    prefix: PathBuf,
    /// `brew`, `npm` or the system's `curl`.
    manager: PathBuf,
    /// The Linux program verified before the services were stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged: Option<[u8; 32]>,
}

/// `path` with its links resolved, as far as it exists.
fn real(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|known| {
            let rest = path.strip_prefix(known).ok()?;
            Some(known.canonicalize().ok()?.join(rest))
        })
        // `join("")` leaves a separator at the end.
        .map_or_else(|| path.to_path_buf(), |path| path.components().collect())
}

/// The group `admin` of macOS. Homebrew gives its folders to it, and whoever is in it may become
/// root anyway.
const MAC_ADMIN: u32 = 80;

/// Whether the user, or for a program also the system, owns `path`, and nobody else may
/// change it.
fn is_safe(path: &Path, or_root: bool) -> bool {
    std::fs::metadata(path).is_ok_and(|found| {
        let owner = found.uid() == current_user() || (or_root && found.uid() == 0);
        owner
            && found.mode() & 0o002 == 0
            && (found.mode() & 0o020 == 0 || adds_nobody(found.gid()))
    })
}

/// Whether a program in `folder` is safe from being replaced. A folder of the system that a group
/// may write to is one the machine's administrator opened to it, as some Linux systems do with
/// `/usr/local/bin`.
fn keeps_programs(folder: &Path) -> bool {
    let is_system = |found: std::fs::Metadata| found.uid() == 0 && found.mode() & 0o002 == 0;
    is_safe(folder, true) || std::fs::metadata(folder).is_ok_and(is_system)
}

/// Whether what group `gid` may change is still the user's own.
fn adds_nobody(gid: u32) -> bool {
    if cfg!(target_os = "macos") {
        return gid == MAC_ADMIN;
    }
    let read = |path| std::fs::read_to_string(path).unwrap_or_default();
    is_private_group(
        &read("/etc/passwd"),
        &read("/etc/group"),
        current_user(),
        gid,
    )
}

/// Whether group `gid` is the one many Linux systems make for each user, named like them, with
/// nobody else in it. New files are open to that group there, so npm's are too. A group that is
/// not in the machine's own files is not known to be one.
fn is_private_group(users: &str, groups: &str, uid: u32, gid: u32) -> bool {
    // `name:password:uid:gid:…` and `name:password:gid:members`.
    fn field(line: &str, at: usize) -> &str {
        line.split(':').nth(at).unwrap_or_default()
    }
    let is = |line: &str, at: usize, id: u32| field(line, at).parse::<u32>() == Ok(id);
    let Some(user) = users.lines().find(|line| is(line, 2, uid)) else {
        return false;
    };
    let name = field(user, 0);
    let mut others = users.lines().filter(|line| !is(line, 2, uid));
    let mut named = groups.lines().filter(|line| is(line, 2, gid)).peekable();
    is(user, 3, gid)
        && !others.any(|line| is(line, 3, gid))
        && named.peek().is_some()
        && named.all(|line| {
            let mut members = field(line, 3).split(',').map(str::trim);
            field(line, 0) == name && members.all(|member| member.is_empty() || member == name)
        })
}

fn named(path: &Path, name: &str) -> bool {
    path.file_name().is_some_and(|found| found == name)
}

/// Whether this program runs in a container.
pub fn in_container() -> bool {
    ["/.dockerenv", "/run/.containerenv"]
        .iter()
        .any(|sign| Path::new(sign).exists())
}

impl Package {
    /// The installation `program` belongs to, or why Tether cannot update it.
    pub fn find(program: &Path, path: Option<&str>) -> Result<Self, Reason> {
        let program = program.canonicalize().map_err(|_| Reason::UnknownInstall)?;
        if program
            .ancestors()
            .any(|folder| folder.extension().is_some_and(|name| name == "app"))
        {
            return Err(Reason::App);
        }
        if program
            .components()
            .any(|part| part == Component::Normal("_npx".as_ref()))
        {
            return Err(Reason::Npx);
        }
        // Both packages have the program at `<root>/bin/tether`.
        let root = program
            .parent()
            .filter(|bin| named(bin, "bin"))
            .and_then(Path::parent)
            .ok_or_else(|| Self::unknown(&program))?;
        if let Some(prefix) = homebrew_prefix(root) {
            return Self::homebrew(root, prefix);
        }
        if root.ends_with(NPM_FOLDERS.iter().collect::<PathBuf>()) {
            let prefix = npm_prefix(root).ok_or(Reason::ProjectPackage)?;
            return Self::npm(root, prefix, path);
        }
        Err(Self::unknown(&program))
    }

    /// A worker installs only its native CLI from the release archive. In particular this is
    /// never a package owning all of ~/.local, nor the symlink of another package manager.
    pub fn linux(program: &Path, home: &Path) -> Result<Self, Reason> {
        let home = home.canonicalize().map_err(|_| Reason::UnknownInstall)?;
        let prefix = home.join(".local");
        let bin = prefix.join("bin");
        let installed = bin.join("tether-fleet");
        if program != installed || !installed.is_file() {
            return Err(Self::unknown(program));
        }
        for path in [&home, &prefix, &bin, &installed] {
            if path.is_symlink() || !is_safe(path, false) {
                return Err(Reason::NotOwned);
            }
        }
        let manager = PathBuf::from("/usr/bin/curl");
        // The unit tests own a miniature filesystem, including the downloader.
        // Check that file and its directory before planning and again before installing.
        #[cfg(test)]
        let manager = home.join(manager.strip_prefix("/").unwrap());
        Self {
            method: Method::Linux,
            prefix,
            manager,
            staged: None,
        }
        .checked(&bin)
    }

    /// Which command of this installation can restart its services.
    pub fn updater(&self) -> &'static str {
        match self.method {
            Method::Linux => "tether-fleet",
            _ => "tether",
        }
    }

    fn unknown(program: &Path) -> Reason {
        let checkout = program.ancestors().any(|folder| {
            ["Core/Cargo.toml", "CACHEDIR.TAG"]
                .iter()
                .any(|sign| folder.join(sign).exists())
        });
        if checkout {
            Reason::Checkout
        } else {
            Reason::UnknownInstall
        }
    }

    fn homebrew(root: &Path, prefix: &Path) -> Result<Self, Reason> {
        let receipt = root
            .parent()
            .map(|keg| keg.join("INSTALL_RECEIPT.json"))
            .and_then(|receipt| std::fs::read(receipt).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or_default();
        if receipt["source"]["tap"] != TAP {
            return Err(Reason::OtherTap);
        }
        Self {
            method: Method::Homebrew,
            prefix: prefix.to_path_buf(),
            manager: prefix.join("bin/brew"),
            staged: None,
        }
        .checked(root)
    }

    fn npm(root: &Path, prefix: &Path, path: Option<&str>) -> Result<Self, Reason> {
        let manager = std::iter::once(prefix.join("bin"))
            .chain(
                path.unwrap_or_default()
                    .split(':')
                    .filter(|folder| folder.starts_with('/'))
                    .map(PathBuf::from),
            )
            .map(|folder| folder.join("npm"))
            .find(|npm| npm.is_file())
            .ok_or(Reason::ManagerMissing)?;
        Self {
            method: Method::Npm,
            prefix: prefix.to_path_buf(),
            manager,
            staged: None,
        }
        .checked(root)
    }

    fn checked(self, root: &Path) -> Result<Self, Reason> {
        if !self.manager.is_file() {
            return Err(Reason::ManagerMissing);
        }
        // Where the manager's path leads, and what is there, which may be a link to elsewhere.
        let leads_to = self.manager.canonicalize().unwrap_or_default();
        let folders = [&self.manager, &leads_to].map(|manager| manager.parent());
        let manager_is_safe = is_safe(&self.manager, true)
            && (folders.iter()).all(|folder| folder.is_some_and(keeps_programs));
        if !is_safe(root, false) || !manager_is_safe {
            return Err(Reason::NotOwned);
        }
        Ok(self)
    }

    /// Checks an installation read from a file again: it still is one, and still this user's.
    pub fn again(&self, home: &Path, path: Option<&str>) -> Result<Self, Reason> {
        let program = self.program(self.updater());
        match self.method {
            Method::Linux => Self::linux(&program, home),
            _ => Self::find(&program, path),
        }
    }

    /// The folder every version of the package is in.
    fn home(&self) -> PathBuf {
        match self.method {
            Method::Linux => self.prefix.join("bin/tether-fleet"),
            Method::Homebrew => self.prefix.join("Cellar/tether"),
            Method::Npm => self
                .prefix
                .join("lib/node_modules")
                .join(NPM_FOLDERS.iter().collect::<PathBuf>()),
        }
    }

    /// A program of the package under the path an update keeps.
    pub fn program(&self, name: &str) -> PathBuf {
        match self.method {
            Method::Linux | Method::Homebrew => self.prefix.join("bin").join(name),
            Method::Npm => self.home().join("bin").join(name),
        }
    }

    /// The folder of the version that is installed now, with `bin`, `driver` and `web`.
    pub fn root(&self) -> Option<PathBuf> {
        if self.method == Method::Linux {
            return None;
        }
        let program = self.program("tether").canonicalize().ok()?;
        Some(program.parent()?.parent()?.to_path_buf())
    }

    /// Whether `program` is one of this package's, whichever version it belongs to and whether
    /// or not it is there now.
    pub fn holds(&self, program: &Path) -> bool {
        if self.method == Method::Linux {
            return program == self.home();
        }
        real(program).starts_with(self.home())
            || (self.method == Method::Homebrew
                && program.parent().map(real) == Some(self.prefix.join("bin"))
                && ["tether", "tether-fleet"]
                    .iter()
                    .any(|name| named(program, name)))
    }

    pub fn manager_name(&self) -> &'static str {
        match self.method {
            Method::Linux => "the Linux release archive",
            Method::Homebrew => "Homebrew",
            Method::Npm => "npm",
        }
    }

    /// What a person runs to do the same by hand.
    pub fn by_hand(&self, version: Option<Version>) -> String {
        match self.method {
            Method::Linux => {
                "install the native tether-fleet from the checked Linux archive".to_owned()
            }
            Method::Homebrew => format!("brew upgrade {FORMULA}"),
            Method::Npm => format!(
                "npm install --global {NPM_PACKAGE}@{}",
                version.map_or_else(|| "latest".to_owned(), |version| version.to_string())
            ),
        }
    }

    fn command(&self, folder: &Folder, variable: Variable, words: &[&str]) -> Command {
        let mut command = Command::new(&self.manager);
        let mut path: Vec<String> = Vec::new();
        // npm is a script that looks for `node`, which is beside it.
        path.extend(self.manager.parent().map(|bin| bin.display().to_string()));
        path.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(str::to_owned));
        command
            .args(words)
            .env_clear()
            .envs(
                KEPT.iter()
                    .filter_map(|name| Some((*name, variable(name)?))),
            )
            .env("PATH", path.join(":"))
            .env("LANG", "en_US.UTF-8")
            // Not a folder whose own settings a package manager would read.
            .current_dir(folder.path());
        match self.method {
            Method::Linux => &mut command,
            Method::Homebrew => command
                .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
                .env("HOMEBREW_NO_ENV_HINTS", "1")
                .env("HOMEBREW_NO_ASK", "1")
                .env("HOMEBREW_NO_COLOR", "1"),
            Method::Npm => command
                .env("npm_config_update_notifier", "false")
                .env("npm_config_color", "false"),
        };
        command
    }

    /// The newest version the package manager offers.
    pub fn newest(&self, tools: &mut Tools) -> Result<Version, Reason> {
        match self.method {
            Method::Linux => {
                return release::newest(&|url, limit| tools.download(self, url, limit));
            }
            Method::Homebrew => {
                tools
                    .work(self, &["update", "--quiet"], REFRESH_LIMIT)
                    .map_err(|_| Reason::LookupFailed)?;
                let words = ["info", "--json=v2", "--formula", FORMULA];
                let answer = tools.query(self, &words).ok_or(Reason::LookupFailed)?;
                version_in(&answer["formulae"][0]["versions"]["stable"])
            }
            Method::Npm => {
                let words = ["view", NPM_PACKAGE, "version", "--json"];
                version_in(&tools.query(self, &words).ok_or(Reason::LookupFailed)?)
            }
        }
        .ok_or(Reason::LookupFailed)
    }

    /// Whether the package manager can install `version`; says the newest one when it had to
    /// ask for it.
    pub fn offers(&mut self, version: Version, tools: &mut Tools) -> Result<(), Reason> {
        let offered = match self.method {
            Method::Linux => {
                self.staged = Some(release::stage(
                    tools.folder,
                    version,
                    std::env::consts::ARCH,
                    &|url, limit| tools.download(self, url, limit),
                )?);
                version
            }
            Method::Homebrew => self.newest(tools)?,
            Method::Npm => {
                let package = format!("{NPM_PACKAGE}@{version}");
                let words = ["view", &package, "version", "--json"];
                // npm fails for a version it does not know, as it does without a network.
                match tools.query(self, &words).as_ref().and_then(version_in) {
                    Some(offered) => offered,
                    None => self.newest(tools)?,
                }
            }
        };
        if offered == version {
            Ok(())
        } else {
            Err(Reason::VersionUnavailable)
        }
    }

    /// A failed drain or an interrupted copy can leave the release waiting for installation.
    pub(crate) fn discard_staged(&mut self, folder: &Folder) {
        if self.staged.take().is_some() {
            let _ = std::fs::remove_file(release::staged(folder));
        }
    }

    /// Runs the installation. What it printed is in the update folder.
    pub fn install(&self, version: Version, tools: &mut Tools) -> Result<(), Reason> {
        match self.method {
            Method::Linux => {
                let home = (tools.variable)("HOME").ok_or(Reason::UnknownInstall)?;
                let checked = self.again(Path::new(&home), None)?;
                release::install(
                    tools.folder,
                    &checked.home(),
                    self.staged.ok_or(Reason::InvalidRelease)?,
                )
            }
            // `offers` said that this version is the newest, the only one it installs.
            Method::Homebrew => tools.work(self, &["upgrade", "--formula", FORMULA], INSTALL_LIMIT),
            Method::Npm => {
                let package = format!("{NPM_PACKAGE}@{version}");
                let prefix = self.prefix.to_str().ok_or(Reason::UnknownInstall)?;
                let words = [
                    "install",
                    "--global",
                    "--prefix",
                    prefix,
                    "--ignore-scripts",
                    "--no-audit",
                    "--no-fund",
                    &package,
                ];
                tools.work(self, &words, INSTALL_LIMIT)
            }
        }
    }
}

fn version_in(value: &Value) -> Option<Version> {
    Version::parse(value.as_str()?)
}

/// `<prefix>` of `<prefix>/Cellar/tether/<version>/libexec`.
fn homebrew_prefix(root: &Path) -> Option<&Path> {
    let formula = root.parent()?.parent()?;
    let cellar = formula.parent()?;
    (named(root, "libexec") && named(formula, "tether") && named(cellar, "Cellar"))
        .then(|| cellar.parent())
        .flatten()
}

/// `<prefix>` of `<prefix>/lib/node_modules/@tether-cli/tether`, where npm keeps its global
/// packages; those of a project are not in a `lib`.
fn npm_prefix(root: &Path) -> Option<&Path> {
    let modules = root.parent()?.parent()?;
    let lib = modules.parent()?;
    (named(modules, "node_modules") && named(lib, "lib"))
        .then(|| lib.parent())
        .flatten()
}

/// What running a package manager needs.
pub struct Tools<'a> {
    pub folder: &'a Folder,
    pub variable: Variable<'a>,
    /// Inherited by the package manager, so that it holds the lock for as long as it runs.
    pub lock: &'a File,
    pub output: Output,
}

impl Tools<'_> {
    fn download(&self, package: &Package, url: &str, limit: usize) -> Option<Vec<u8>> {
        // Allow ten minutes for both architectures and the dashboard, as in Fleet Flow.
        // Leave curl five seconds to exit before the parent stops it.
        let seconds = if url.ends_with("-linux.tar.gz") {
            600
        } else {
            55
        };
        let max_time = seconds.to_string();
        // --disable first: a local curl configuration must never change the request.
        let words = [
            "--disable",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--location",
            "--fail",
            "--silent",
            "--max-time",
            &max_time,
            url,
        ];
        let command = package.command(self.folder, self.variable, &words);
        query_with_timeout(
            command,
            limit,
            &Patience::new(&Cancel::default(), Duration::ZERO),
            Duration::from_secs(seconds + 5),
        )
    }

    fn query(&self, package: &Package, words: &[&str]) -> Option<Value> {
        let cancel = Cancel::default();
        let patience = Patience::new(&cancel, Duration::ZERO);
        let command = package.command(self.folder, self.variable, words);
        let bytes = query(Some(command), QUERY_BYTES, &patience)?;
        serde_json::from_slice(&bytes).ok()
    }

    fn work(&mut self, package: &Package, words: &[&str], limit: Duration) -> Result<(), Reason> {
        let cancel = Cancel::default();
        let patience = Patience::new(&cancel, Duration::ZERO);
        let command = package.command(self.folder, self.variable, words);
        let limits = Limits {
            deadline: Instant::now() + limit,
            patience: &patience,
            leave: false,
            disk_low: &|| false,
        };
        let output = &mut self.output;
        let (ended, _) = work(Some(command), self.lock.as_fd(), false, &limits, |text| {
            output.add(text);
        });
        match ended {
            Ended::Exited(true) => Ok(()),
            Ended::TimedOut => Err(Reason::InstallTimeout),
            Ended::NotStarted => Err(Reason::ManagerMissing),
            _ => Err(Reason::InstallFailed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &str = "root:x:0:0:root:/root:/bin/bash\n\
                         someone:x:1000:1000:,,,:/home/someone:/bin/bash\n\
                         other:x:1001:1001::/home/other:/bin/sh\n+::::::\n";

    #[test]
    fn only_a_group_of_the_user_alone_is_private() {
        let private = |users: &str, groups: &str, gid| is_private_group(users, groups, 1000, gid);
        let groups = "root:x:0:\nsomeone:x:1000:\nother:x:1001:\nstaff:x:50:someone\n";
        assert!(private(USERS, groups, 1000));
        assert!(private(USERS, "someone:x:1000:someone", 1000));
        // Another user's group, one of the system, and one the files do not know.
        for gid in [1001, 50, 0, 4000] {
            assert!(!private(USERS, groups, gid), "{gid}");
        }
        // Somebody else is in it, by either of the two ways.
        assert!(!private(USERS, "someone:x:1000:someone,other", 1000));
        let shared = USERS.replace("1001:1001", "1001:1000");
        assert!(!private(&shared, groups, 1000));
        // One group for all users, whoever is in it now.
        assert!(!private(USERS, "users:x:1000:", 1000));
        assert!(!private(USERS, "", 1000));
        assert!(!private("", groups, 1000));
    }
}
