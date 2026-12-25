//! Runs Tether's long-lived programs as services of the logged-in user, and checks, restarts and
//! removes them: a LaunchAgent on macOS, a systemd user unit on Linux. `tether service`,
//! `tether hub service`, `tether-hub service` and `tether-fleet service` are built on it, and
//! `tether-fleet doctor service` reads what it writes.
//!
//! Three kinds of service exist ([`Kind`]): the hub, a Mac joined to a hub, and the disposable
//! workers of a machine.
//! The programs check their own options; this crate writes the unit, starts it, waits for the
//! program's own answer and takes the unit away again when none comes.
//!
//! Rules that hold everywhere:
//!
//! - Never root. Every unit belongs to the user who runs the command.
//! - No secret in a unit: the environment is a fixed list of names ([`environment`]).
//! - Tether touches only units it wrote. Each carries a marker with a digest of the rest of the
//!   file ([`unit`]); a unit without one, or edited since, is not replaced without `--force`,
//!   and a foreign one never.
//! - The service manager is reached through a [`manager::System`], which tests replace with a
//!   stand-in: no test loads a unit on the machine that runs it.

pub mod command;
pub mod environment;
pub mod files;
pub mod log;
pub mod manager;
pub mod ops;
pub mod unit;
pub mod workers;
pub mod wsl;

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The release app's bundle identifier, from which every other name follows.
pub const RELEASE_BUNDLE_IDENTIFIER: &str = "dev.tether.Tether";
/// Names the build a program outside an app bundle belongs to (as in `tether-core`'s identity).
pub const BUNDLE_IDENTIFIER_VARIABLE: &str = "TETHER_BUNDLE_ID";

/// What a service runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// `tether hub serve` (with or without `--join`), or `tether-hub serve`.
    Hub,
    /// `tether serve --hub …`: a Mac joined to a hub.
    Mac,
    /// `tether-fleet worker run <workers.json>`: the disposable workers of a machine.
    Workers,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Hub, Kind::Mac, Kind::Workers];

    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "hub" => Some(Self::Hub),
            "mac" => Some(Self::Mac),
            "workers" => Some(Self::Workers),
            _ => None,
        }
    }

    /// `hub`, `mac` or `workers`: the word on the command line and in labels.
    pub fn word(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Mac => "mac",
            Self::Workers => "workers",
        }
    }

    /// How people call it in sentences.
    pub fn spoken(self) -> &'static str {
        match self {
            Self::Hub => "the hub",
            Self::Mac => "this Mac's link to the hub",
            Self::Workers => "this machine's workers",
        }
    }

    /// How long the system waits after asking the program to stop before it kills it. Longer
    /// than the program's own cleanup: the hub closes its connections and saves its state; a
    /// Mac stops its daemon, which may take 20 seconds; a worker may finish retiring a device
    /// someone held.
    pub fn stop_timeout(self) -> Duration {
        match self {
            Self::Hub => Duration::from_secs(60),
            Self::Mac => Duration::from_secs(120),
            Self::Workers => Duration::from_secs(30 * 60),
        }
    }

    /// Whether launchd may run it at its throttled priority. Devices need the processor when
    /// someone uses them, so only the hub may.
    pub fn may_be_throttled(self) -> bool {
        self == Self::Hub
    }

    /// Whether the service runs devices: a Mac, or a hub that joins this Mac (`--join`), whose
    /// daemon has the same cleanup to finish and needs the processor as much.
    pub fn runs_devices(self, arguments: &[String]) -> bool {
        match self {
            Self::Mac => true,
            Self::Hub => arguments.iter().any(|word| word == "--join"),
            Self::Workers => false,
        }
    }

    /// [`Kind::stop_timeout`] for a service with these arguments: a hub with `--join` stops this
    /// Mac's daemon first and itself after it, so it gets the time of both.
    pub fn stop_timeout_for(self, arguments: &[String]) -> Duration {
        if self == Self::Hub && self.runs_devices(arguments) {
            Self::Mac.stop_timeout() + self.stop_timeout()
        } else {
            self.stop_timeout()
        }
    }

    /// [`Kind::may_be_throttled`] for a service with these arguments.
    pub fn may_be_throttled_for(self, arguments: &[String]) -> bool {
        self.may_be_throttled() && !self.runs_devices(arguments)
    }

    /// The option that names the state folder in the program's arguments, if the kind has one.
    pub fn state_option(self) -> Option<&'static str> {
        match self {
            Self::Hub | Self::Mac => Some("--state-dir"),
            Self::Workers => None,
        }
    }
}

/// Which build of Tether the service belongs to: Debug builds use other names than the release,
/// as everything else of theirs does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    bundle_identifier: String,
}

impl Identity {
    pub fn release() -> Self {
        Self {
            bundle_identifier: RELEASE_BUNDLE_IDENTIFIER.to_owned(),
        }
    }

    /// One of Tether's own identifiers (`dev.tether.Tether` or `dev.tether.Tether.<variant>`);
    /// anything else is the release.
    pub fn resolving(bundle_identifier: Option<&str>) -> Self {
        match bundle_identifier {
            Some(id)
                if id
                    .strip_prefix(RELEASE_BUNDLE_IDENTIFIER)
                    .is_some_and(|rest| {
                        rest.is_empty()
                            || (rest.len() > 1
                                && rest.starts_with('.')
                                && rest[1..]
                                    .chars()
                                    .all(|c| c.is_ascii_alphanumeric() || c == '-'))
                    }) =>
            {
                Self {
                    bundle_identifier: id.to_owned(),
                }
            }
            _ => Self::release(),
        }
    }

    /// The build a program at `executable` belongs to, by the rule the app's helpers use:
    /// `TETHER_BUNDLE_ID` when set, else the app bundle the program is inside (its
    /// `Info.plist`), else the release. `tether`, `tether-hub` and `tether-fleet` all use it, so
    /// a Debug build's commands find a Debug build's services.
    pub fn for_program(executable: &Path, variable: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(id) = variable(BUNDLE_IDENTIFIER_VARIABLE).filter(|id| !id.is_empty()) {
            return Self::resolving(Some(&id));
        }
        Self::resolving(enclosing_bundle_identifier(executable).as_deref())
    }

    /// The build named by `TETHER_BUNDLE_ID`, for programs that live outside the app.
    pub fn from_environment(variable: impl Fn(&str) -> Option<String>) -> Self {
        Self::resolving(variable(BUNDLE_IDENTIFIER_VARIABLE).as_deref())
    }

    pub fn bundle_identifier(&self) -> &str {
        &self.bundle_identifier
    }

    /// `debug` for a Debug build, `None` for the release.
    pub fn variant(&self) -> Option<&str> {
        self.bundle_identifier
            .strip_prefix(RELEASE_BUNDLE_IDENTIFIER)
            .and_then(|rest| rest.strip_prefix('.'))
    }

    /// "Tether", or "Tether Debug": the name of the build's folders.
    pub fn display_name(&self) -> String {
        match self.variant() {
            None => "Tether".to_owned(),
            Some(variant) => {
                let mut chars = variant.chars();
                let first: String = chars
                    .next()
                    .map(|c| c.to_uppercase().collect())
                    .unwrap_or_default();
                format!("Tether {first}{}", chars.as_str())
            }
        }
    }
}

/// One service: a kind, and the suffix that tells two of the same kind apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    pub kind: Kind,
    /// Eight hex digits from the state folder, when it is not the default one.
    pub suffix: Option<String>,
}

impl Service {
    pub fn new(kind: Kind, suffix: Option<String>) -> Self {
        Self { kind, suffix }
    }

    /// The launchd label: `dev.tether.Tether.service.hub`, `dev.tether.Tether.debug.service.mac`,
    /// `dev.tether.Tether.service.hub.1a2b3c4d`.
    pub fn label(&self, identity: &Identity) -> String {
        let mut label = format!(
            "{}.service.{}",
            identity.bundle_identifier,
            self.kind.word()
        );
        if let Some(suffix) = &self.suffix {
            label.push('.');
            label.push_str(suffix);
        }
        label
    }

    /// The systemd unit's name: `tether-hub.service`, `tether-debug-hub.service`,
    /// `tether-hub-1a2b3c4d.service`.
    pub fn unit_name(&self, identity: &Identity) -> String {
        let mut name = String::from("tether-");
        if let Some(variant) = identity.variant() {
            name.push_str(&variant.to_ascii_lowercase());
            name.push('-');
        }
        name.push_str(self.kind.word());
        if let Some(suffix) = &self.suffix {
            name.push('-');
            name.push_str(suffix);
        }
        name.push_str(".service");
        name
    }

    /// The prefix every label of this kind starts with, suffixed or not.
    fn label_stem(kind: Kind, identity: &Identity) -> String {
        format!("{}.service.{}", identity.bundle_identifier, kind.word())
    }

    fn unit_stem(kind: Kind, identity: &Identity) -> String {
        Self::new(kind, None)
            .unit_name(identity)
            .trim_end_matches(".service")
            .to_owned()
    }

    /// Reads the service a unit's file name belongs to, if it is one of this build's.
    pub fn from_file_name(name: &str, platform: Platform, identity: &Identity) -> Option<Self> {
        for kind in Kind::ALL {
            let (stem, rest) = match platform {
                Platform::Launchd => {
                    let stem = Self::label_stem(kind, identity);
                    (stem, name.strip_suffix(".plist")?)
                }
                Platform::Systemd => {
                    let stem = Self::unit_stem(kind, identity);
                    (stem, name.strip_suffix(".service")?)
                }
            };
            let Some(tail) = rest.strip_prefix(&stem) else {
                continue;
            };
            let separator = match platform {
                Platform::Launchd => '.',
                Platform::Systemd => '-',
            };
            match tail {
                "" => return Some(Self::new(kind, None)),
                tail => {
                    let suffix = tail.strip_prefix(separator)?;
                    if suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Some(Self::new(kind, Some(suffix.to_owned())));
                    }
                }
            }
        }
        None
    }
}

/// The short, stable suffix for a state folder that is not the default one: the first eight hex
/// digits of its digest, so two hubs with two folders get two services, and one folder however
/// it is written (`/x/hub`, `/x/hub/`, `/x/./hub`, a link to it) one service.
pub fn suffix_for(folder: &Path, default: Option<&Path>) -> Option<String> {
    let folder = normalized(folder);
    if default.is_some_and(|default| normalized(default) == folder) {
        return None;
    }
    let digest = digest(folder.as_os_str().as_encoded_bytes());
    Some(digest[..8].to_owned())
}

/// The real path of the longest part of `path` that exists, with the rest added without `.`,
/// `..` or empty parts.
pub fn normalized(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    let real = loop {
        if let Ok(real) = existing.canonicalize() {
            break real;
        }
        match (
            existing.file_name().map(ToOwned::to_owned),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            // `..`, `.` or the root at the end: drop it and keep looking.
            _ => match existing.parent() {
                Some(parent) => {
                    rest.push(
                        existing
                            .components()
                            .next_back()
                            .map(|part| part.as_os_str().to_owned())
                            .unwrap_or_default(),
                    );
                    existing = parent.to_path_buf();
                }
                None => break existing.clone(),
            },
        }
    };
    let mut result = real;
    for part in rest.iter().rev() {
        match Path::new(part).components().next() {
            Some(Component::ParentDir) => {
                result.pop();
            }
            Some(Component::Normal(name)) => result.push(name),
            _ => {}
        }
    }
    result
}

/// The service manager of this kind of system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// macOS: a LaunchAgent in the user's `gui/<uid>` domain.
    Launchd,
    /// Linux: a unit of the user's systemd instance.
    Systemd,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Launchd
        } else {
            Self::Systemd
        }
    }
}

/// Where the user's things are: the home folder and the XDG folders the environment names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`, when set to an absolute folder.
    pub config_home: Option<PathBuf>,
    /// `$XDG_STATE_HOME`, when set to an absolute folder.
    pub state_home: Option<PathBuf>,
}

impl Home {
    /// From the environment; `None` without an absolute `HOME`.
    pub fn from_environment(variable: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let absolute = |name: &str| {
            variable(name)
                .filter(|value| value.starts_with('/'))
                .map(PathBuf::from)
        };
        Some(Self {
            home: absolute("HOME")?,
            config_home: absolute("XDG_CONFIG_HOME"),
            state_home: absolute("XDG_STATE_HOME"),
        })
    }

    /// The folder units go in.
    pub fn unit_folder(&self, platform: Platform) -> PathBuf {
        match platform {
            Platform::Launchd => self.home.join("Library/LaunchAgents"),
            Platform::Systemd => self
                .config_home
                .clone()
                .unwrap_or_else(|| self.home.join(".config"))
                .join("systemd/user"),
        }
    }

    /// The unit's file.
    pub fn unit_path(&self, platform: Platform, identity: &Identity, service: &Service) -> PathBuf {
        let name = match platform {
            Platform::Launchd => format!("{}.plist", service.label(identity)),
            Platform::Systemd => service.unit_name(identity),
        };
        self.unit_folder(platform).join(name)
    }

    /// The log a service writes on macOS: `~/Library/Logs/Tether/hub.log`. On Linux the journal
    /// keeps it, so there is none.
    pub fn log_path(
        &self,
        platform: Platform,
        identity: &Identity,
        service: &Service,
    ) -> Option<PathBuf> {
        match platform {
            Platform::Systemd => None,
            Platform::Launchd => {
                let mut name = service.kind.word().to_owned();
                if let Some(suffix) = &service.suffix {
                    name.push('-');
                    name.push_str(suffix);
                }
                Some(
                    self.home
                        .join("Library/Logs")
                        .join(identity.display_name())
                        .join(format!("{name}.log")),
                )
            }
        }
    }

    /// The hub's default state folder, as `tether hub serve` finds it without options.
    pub fn default_hub_state(&self) -> PathBuf {
        self.state_home
            .clone()
            .unwrap_or_else(|| self.home.join(".local/state"))
            .join("tether-hub")
    }

    /// A standalone Mac's default state folder.
    pub fn default_mac_state(&self) -> PathBuf {
        self.home
            .join("Library/Application Support/Tether/standalone")
    }
}

/// The `CFBundleIdentifier` of the app bundle `executable` is inside, if it is in one.
fn enclosing_bundle_identifier(executable: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    let bundle = resolved
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))?;
    let info = plist::Value::from_file(bundle.join("Contents/Info.plist")).ok()?;
    info.as_dictionary()?
        .get("CFBundleIdentifier")?
        .as_string()
        .map(str::to_owned)
}

/// A 64-bit FNV-1a digest as 16 hex digits. Not a secret's protection: it tells a unit Tether
/// wrote from one edited since, and names state folders apart. Stable across builds and
/// platforms, unlike the standard library's hasher.
pub fn digest(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Refuses to run as root: a service of root would run devices and the hub with every
/// permission, and its files would belong to nobody who uses them.
/// `command` is what the person ran (`tether service`, `tether-hub service`).
pub fn refuse_root(variable: impl Fn(&str) -> Option<String>, command: &str) -> Result<(), String> {
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0;
    check_not_root(root, variable("SUDO_USER").is_some(), command)
}

fn check_not_root(root: bool, sudo: bool, command: &str) -> Result<(), String> {
    if root || sudo {
        return Err(format!(
            "Run {command} as the user the service is for, without sudo: it installs a service of the logged-in user, never one of root."
        ));
    }
    Ok(())
}

/// The user's name, for the sentences that tell them what to run.
pub fn user_name(variable: impl Fn(&str) -> Option<String>) -> String {
    variable("USER")
        .or_else(|| variable("LOGNAME"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "$USER".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_builds_use_other_names_than_the_release() {
        let release = Identity::release();
        let debug = Identity::resolving(Some("dev.tether.Tether.debug"));
        let hub = Service::new(Kind::Hub, None);
        assert_eq!(hub.label(&release), "dev.tether.Tether.service.hub");
        assert_eq!(hub.label(&debug), "dev.tether.Tether.debug.service.hub");
        assert_eq!(hub.unit_name(&release), "tether-hub.service");
        assert_eq!(hub.unit_name(&debug), "tether-debug-hub.service");
        assert_eq!(debug.display_name(), "Tether Debug");
        for other in [
            "com.example.app",
            "dev.tether.Tetherx",
            "dev.tether.Tether.",
            "dev.tether.Tether.a/b",
        ] {
            assert_eq!(Identity::resolving(Some(other)), release);
        }
        let home = Home {
            home: "/Users/someone".into(),
            config_home: None,
            state_home: None,
        };
        assert_eq!(
            home.unit_path(Platform::Launchd, &debug, &hub),
            Path::new(
                "/Users/someone/Library/LaunchAgents/dev.tether.Tether.debug.service.hub.plist"
            )
        );
        assert_eq!(
            home.log_path(Platform::Launchd, &debug, &hub).unwrap(),
            Path::new("/Users/someone/Library/Logs/Tether Debug/hub.log")
        );
        assert_eq!(
            home.unit_path(Platform::Systemd, &release, &hub),
            Path::new("/Users/someone/.config/systemd/user/tether-hub.service")
        );
        assert_eq!(home.log_path(Platform::Systemd, &release, &hub), None);
    }

    #[test]
    fn two_state_folders_get_two_stable_names() {
        let default = Path::new("/Users/someone/.local/state/tether-hub");
        assert_eq!(suffix_for(default, Some(default)), None);
        let first = suffix_for(Path::new("/Users/someone/hub one"), Some(default)).unwrap();
        let second = suffix_for(Path::new("/Users/someone/hub two"), Some(default)).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.len(), 8);
        // Stable: the same folder gives the same suffix in every build.
        assert_eq!(
            suffix_for(Path::new("/Users/someone/hub one"), None).unwrap(),
            first
        );
    }

    #[test]
    fn one_folder_however_written_is_one_service() {
        let folder = tempfile::tempdir().unwrap();
        let real = folder.path().join("hub");
        std::fs::create_dir(&real).unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let expected = suffix_for(&real, None).unwrap();
        for written in [
            format!("{}/", real.display()),
            format!("{}/./hub", folder.path().display()),
            format!("{}/other/../hub", folder.path().display()),
            link.display().to_string(),
        ] {
            assert_eq!(
                suffix_for(Path::new(&written), None).unwrap(),
                expected,
                "{written}"
            );
        }
        // A folder that does not exist yet, written two ways.
        let missing = folder.path().join("later/hub");
        let other = format!("{}/./later//hub/", folder.path().display());
        assert_eq!(normalized(&missing), normalized(Path::new(&other)));
        assert_eq!(
            normalized(&missing),
            real.canonicalize()
                .unwrap()
                .parent()
                .unwrap()
                .join("later/hub")
        );
        // The default folder, written another way, needs no suffix.
        assert_eq!(suffix_for(&link, Some(&real)), None);
        assert_eq!(digest(b""), "cbf29ce484222325");
        let identity = Identity::release();
        for platform in [Platform::Launchd, Platform::Systemd] {
            for service in [
                Service::new(Kind::Hub, Some(expected.clone())),
                Service::new(Kind::Workers, None),
            ] {
                let home = Home {
                    home: "/home/someone".into(),
                    config_home: None,
                    state_home: None,
                };
                let path = home.unit_path(platform, &identity, &service);
                let name = path.file_name().unwrap().to_str().unwrap();
                assert_eq!(
                    Service::from_file_name(name, platform, &identity),
                    Some(service)
                );
            }
        }
        assert_eq!(
            Service::from_file_name("com.example.hub.plist", Platform::Launchd, &identity),
            None
        );
        assert_eq!(
            Service::from_file_name(
                "dev.tether.Tether.service.hub.plist",
                Platform::Launchd,
                &Identity::resolving(Some("dev.tether.Tether.debug"))
            ),
            None
        );
    }

    #[test]
    fn refuses_root_and_sudo() {
        assert!(
            check_not_root(true, false, "tether-hub service")
                .unwrap_err()
                .starts_with("Run tether-hub service as the user")
        );
        assert!(check_not_root(false, true, "tether service").is_err());
        assert!(check_not_root(false, false, "tether service").is_ok());
    }
}
