//! The private file that says what one machine keeps ready. Strict on purpose: an unknown field, a
//! loose permission or an oversized file is refused before anything starts.
use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use rustix::fs::{FileType, Mode, OFlags, fstat, open};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::{Platform, auto, save};
use tether_hub_link::creation::Rules;
use tether_hub_link::lease::Feature;

use super::sandbox::{self, Sandbox};

pub const MAX_FILE: u64 = 64 * 1024;
pub const MAX_SLOTS: u8 = 16;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkersFile {
    pub version: u32,
    pub hub: String,
    pub pool: PathBuf,
    pub state: PathBuf,
    pub tokens: PathBuf,
    /// The program that starts each worker: the `tether` command, or on a machine that is not a
    /// Mac `tether-fleet`. Defaults to the one next to this program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon: Option<PathBuf>,
    #[serde(default)]
    pub limits: Limits,
    /// The names under which somebody who holds a device through the hub may save it as a new
    /// version: whole names, or beginnings that end with `*`. None unless the operator lists some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub save: Vec<String>,
    /// Whether an administrator of the hub may have a version removed that nothing here uses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remote_remove: bool,
    /// Whether an administrator of the hub may have Tether on this machine updated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hub_updates: bool,
    /// What to keep. A supervisor adds the kinds it learned behind the file's own, in memory.
    pub targets: Vec<Target>,
    /// The platforms of which a kind is learned from the bookings nothing here answered: the
    /// file's `learn_kinds` target, which [`WorkersFile::load`] takes out of `targets`.
    #[serde(skip)]
    pub learn_kinds: Vec<Platform>,
}

/// Defaults fit a Mac with 16 GB: 6 GB kept for macOS and the supervisor leaves 10 GB, room for
/// three iOS simulators at 3 GB each or two Android emulators at 4 GB each.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub total: u8,
    pub ios: u8,
    pub android: u8,
    pub boots: u8,
    pub reserve_gb: f64,
    pub ios_gb: f64,
    pub android_gb: f64,
    pub free_disk_gb: f64,
    /// Additional free space counted per Android data volume on the container engine's disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container_disk_bytes: Option<u64>,
    /// The memory pressure at which nothing starts ahead of a booking and an unused started device
    /// is given back. Without it the supervisor stops at `warn` and each worker keeps its own rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure: Option<PressureLimit>,
    /// The share of memory in percent that has to be free before anything starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_memory: Option<u8>,
    pub on_demand: u8,
    /// Slots kept for unstarted devices of one platform, beside `on_demand`.
    pub on_demand_ios: u8,
    pub on_demand_android: u8,
    /// Grants a baseline needs in 30 days before a learned count is above 0.
    pub learn_after: u32,
    pub resume_after: String,
    pub stalled_after: String,
    pub stalled_factor: u32,
    pub idle: String,
    pub fill_delay: String,
    pub drain_grace: String,
    pub approve: Vec<String>,
    /// What agents may use of the devices they hold beside the tools. adb goes to Android
    /// workers alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offer: Vec<Feature>,
    /// Warn about a saved device older than this, such as `30d`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline_max_age: Option<String>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 3,
            ios: 3,
            android: 2,
            boots: 1,
            reserve_gb: 6.0,
            ios_gb: 3.0,
            android_gb: 4.0,
            free_disk_gb: 30.0,
            container_disk_bytes: None,
            pressure: None,
            free_memory: None,
            on_demand: 0,
            on_demand_ios: 0,
            on_demand_android: 0,
            learn_after: 3,
            resume_after: "60s".into(),
            stalled_after: "2m".into(),
            stalled_factor: 3,
            idle: "15m".into(),
            fill_delay: "10s".into(),
            drain_grace: "10m".into(),
            approve: Vec::new(),
            offer: Vec::new(),
            baseline_max_age: None,
        }
    }
}

/// The memory pressure at which something waits, in the words `tether serve` has for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PressureLimit {
    Off,
    Warn,
    Critical,
}

impl PressureLimit {
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Off, Self::Warn, Self::Critical]
            .into_iter()
            .find(|limit| limit.word() == text.trim())
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Critical => "critical",
        }
    }

    /// Whether macOS's pressure level `level` (1 normal, 2 warning, 4 critical) reaches it.
    pub fn reached(self, level: i32) -> bool {
        match self {
            Self::Off => false,
            Self::Warn => level >= 2,
            Self::Critical => level >= 4,
        }
    }
}

/// The most memory in percent that may be asked to be free.
pub const MOST_FREE_MEMORY: u8 = 90;

impl Limits {
    /// The pressure at which the supervisor starts nothing.
    pub fn pressure_limit(&self) -> PressureLimit {
        self.pressure.unwrap_or(PressureLimit::Warn)
    }

    /// All slots kept for unstarted devices.
    pub fn on_demand_total(&self) -> u32 {
        u32::from(self.on_demand)
            + u32::from(self.on_demand_ios)
            + u32::from(self.on_demand_android)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// The baseline as the file names it. Empty for a target that names a model and an OS version
    /// instead, until [`WorkersFile::resolve`] fills in the automatic recipe.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub baseline: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// What this target's workers may make once a booking asks for it, in place of a baseline.
    /// They wait without a device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<Create>,
    /// How many workers a `create` target has, waiting and in use together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<u8>,
    #[serde(default)]
    pub ready: u8,
    #[serde(default)]
    pub started: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most: Option<u8>,
    /// Its simulators run in a sandbox of macOS: `true`, or with the ports they reach.
    #[serde(
        default,
        deserialize_with = "sandbox::read",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox: Option<Sandbox>,
    /// Alone in its target: learn which kinds of device to keep, of these platforms.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learn_kinds: Vec<Platform>,
    /// Not of the file: one started device of a kind the supervisor learned.
    #[serde(skip)]
    pub learned: bool,
}

/// An operator's rules for devices that are made on demand, with their one spelling.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "Rules", into = "Rules")]
pub struct Create {
    pub rules: Rules,
    /// The rules as a worker's `--fleet-create` gets them.
    pub text: String,
    /// What the slots, the status and the counts call this target. Other rules make another
    /// name, so a worker that waits with the old ones is no longer wanted.
    name: String,
}

impl TryFrom<Rules> for Create {
    type Error = String;

    fn try_from(rules: Rules) -> Result<Self, String> {
        rules.check()?;
        let text = serde_json::to_string(&rules).map_err(|_| "create cannot be read.")?;
        // The daemon reads no longer text.
        Rules::parse(&text)?;
        let digest = tether_service::digest(text.as_bytes());
        let name = format!("create-{}-{}", rules.platform, &digest[..8]);
        Ok(Self { rules, text, name })
    }
}

impl From<Create> for Rules {
    fn from(create: Create) -> Self {
        create.rules
    }
}

impl Create {
    /// The platform of every device these workers make, or `None` when each serves either.
    pub fn platform(&self) -> Option<Platform> {
        match (self.rules.ios(), self.rules.android()) {
            (true, true) => None,
            (_, android) => Some(if android {
                Platform::Android
            } else {
                Platform::Ios
            }),
        }
    }
}

/// What one worker starts with.
#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// A baseline as the workers file names it.
    Baseline(&'a str),
    /// The rules for a device that is made for a booking.
    Create(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Started {
    Count(u8),
    Learn { most: u8 },
}

impl Target {
    /// One started device of a learned kind, from its automatic recipe with its digest.
    pub fn learned(baseline: String) -> Self {
        Self {
            baseline,
            platform: None,
            model: None,
            os: None,
            create: None,
            slots: None,
            ready: 1,
            started: 1.into(),
            most: None,
            sandbox: None,
            learn_kinds: Vec::new(),
            learned: true,
        }
    }

    pub fn started(&self) -> Started {
        match (&self.started, self.most) {
            (Value::String(word), Some(most)) if word == "learn" => Started::Learn { most },
            (Value::Number(n), _) => Started::Count(n.as_u64().unwrap_or(0) as u8),
            _ => Started::Count(0),
        }
    }

    /// The name of the automatic recipe, without a version, for a target that names a kind.
    pub fn automatic(&self) -> Option<String> {
        auto::name(self.model.as_deref()?, self.os.as_deref()?)
    }

    /// Whether this target runs the baseline `id`, or any version of it for an automatic one.
    pub fn uses(&self, id: &str) -> bool {
        match self.automatic() {
            Some(name) => id.split_once('@').is_some_and(|(found, _)| found == name),
            None => self.id() == id,
        }
    }

    /// How many workers this target wants: free ones for a baseline, all of them for `create`.
    pub fn wanted(&self) -> u8 {
        self.slots.unwrap_or(self.ready)
    }

    pub fn source(&self) -> Source<'_> {
        match &self.create {
            Some(create) => Source::Create(&create.text),
            None => Source::Baseline(&self.baseline),
        }
    }

    /// The baseline exactly as named, digest included, or the name of the `create` rules. A
    /// sandbox is part of it: a device that runs without it, or reaches other ports, is not what
    /// the target wants.
    pub fn recipe(&self) -> Cow<'_, str> {
        let name = match &self.create {
            Some(create) => &create.name,
            None => &self.baseline,
        };
        match &self.sandbox {
            Some(sandbox) => sandbox::recipe(name, sandbox).into(),
            None => name.into(),
        }
    }

    /// Whether the sandbox fits a target of `platform`, or the rest of a sentence about it that
    /// says why not.
    pub fn sandboxes(&self, platform: Platform) -> Result<(), &'static str> {
        if self.sandbox.is_some() && platform == Platform::Android {
            Err(
                "has a sandbox, which is for iOS simulators. An Android emulator has its own rules.",
            )
        } else {
            Ok(())
        }
    }

    /// The baseline's name and version, without the digest. Learned counts are kept by this.
    pub fn id(&self) -> &str {
        if let Some(create) = &self.create {
            return &create.name;
        }
        self.baseline
            .split_once('#')
            .map_or(self.baseline.as_str(), |(id, _)| id)
    }
}

/// Parsed durations, checked once.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub idle: Duration,
    pub fill_delay: Duration,
    pub drain_grace: Duration,
    pub resume_after: Duration,
    pub stalled_after: Duration,
}

pub fn duration(text: &str, field: &str, min: u64, max: u64) -> Result<Duration, String> {
    let (digits, unit) = match text.char_indices().last() {
        Some((index, 's')) => (&text[..index], 1),
        Some((index, 'm')) => (&text[..index], 60),
        Some((index, 'h')) => (&text[..index], 3600),
        _ => ("", 0),
    };
    let seconds =
        (!digits.is_empty() && digits.len() <= 6 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<u64>().ok())
            .flatten()
            .map(|n| n * unit);
    match seconds {
        Some(s) if (min..=max).contains(&s) => Ok(Duration::from_secs(s)),
        _ => Err(format!(
            "limits.{field} needs a duration such as 90s, 15m or 1h, from {min} to {max} seconds."
        )),
    }
}

/// The age of a saved device, in days or hours.
pub fn age(text: &str, field: &str) -> Result<Duration, String> {
    let hours = match text.char_indices().last() {
        Some((index, 'd')) => (&text[..index], 24),
        Some((index, 'h')) => (&text[..index], 1),
        _ => ("", 0),
    };
    let (digits, unit) = hours;
    (!digits.is_empty() && digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
        .map(|n| n * unit)
        .filter(|hours| (1..=3650 * 24).contains(hours))
        .map(|hours| Duration::from_secs(hours * 3600))
        .ok_or_else(|| format!("{field} needs an age such as 30d or 12h, up to 3650d."))
}

fn plain_absolute(path: &Path, field: &str) -> Result<(), String> {
    let text = path.to_str().unwrap_or_default();
    if !path.is_absolute()
        || text.len() > 512
        || text.chars().any(char::is_control)
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(format!(
            "{field} needs an absolute path without . or .. parts."
        ));
    }
    Ok(())
}

/// An `https://` origin, or `http://` to this Mac only. The host is compared whole, so a name
/// such as `127.0.0.1.example.com` is not this Mac. No path, query, fragment or credentials.
fn hub_origin(hub: &str) -> bool {
    use tether_fleet_client::remote_connect::RemoteUrl;
    if hub.len() > 2048 || hub.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Ok(url) = RemoteUrl::origin(hub, "hub") else {
        return false;
    };
    // `origin` accepts a trailing slash as an empty path. Refuse it too, so the file names
    // exactly the origin each worker is given.
    if hub
        .split_once("://")
        .is_none_or(|(_, rest)| rest.contains('/'))
    {
        return false;
    }
    url.tls() || matches!(url.host(), "127.0.0.1" | "localhost" | "::1")
}

impl WorkersFile {
    /// Opens without following a link and refuses anything group or others can read.
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_with_source(path).map(|(file, _)| file)
    }

    /// Join and leave compare the exact settings that passed validation.
    pub(crate) fn load_with_source(path: &Path) -> Result<(Self, Vec<u8>), String> {
        if !path.is_absolute() {
            return Err("Give the workers file as an absolute path.".into());
        }
        let fd: OwnedFd = open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| {
            "Cannot open the workers file. Check the path and that it is not a link.".to_string()
        })?;
        let info = fstat(&fd).map_err(|_| "Cannot read the workers file.".to_string())?;
        if FileType::from_raw_mode(info.st_mode) != FileType::RegularFile
            || info.st_uid != rustix::process::geteuid().as_raw()
            || info.st_mode & 0o077 != 0
        {
            return Err(
                "The workers file must be a regular file owned by this account with mode 0600."
                    .into(),
            );
        }
        if info.st_size as u64 > MAX_FILE {
            return Err("The workers file is larger than 64 KiB.".into());
        }
        let mut bytes = Vec::new();
        File::from(fd)
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read the workers file.".to_string())?;
        if bytes.len() as u64 > MAX_FILE {
            return Err("The workers file is larger than 64 KiB.".into());
        }
        // serde_json reports the line and column only, never the file's text.
        let mut file: Self = serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "The workers file is not valid: {}.",
                error.to_string().replace('`', "")
            )
        })?;
        file.validate()?;
        file.take_learning();
        Ok((file, bytes))
    }

    /// Takes the `learn_kinds` target out of the others, which each keep something named.
    fn take_learning(&mut self) {
        if let Some(index) = (self.targets.iter()).position(|one| !one.learn_kinds.is_empty()) {
            self.learn_kinds = self.targets.remove(index).learn_kinds;
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("This workers file needs \"version\": 1.".into());
        }
        if !hub_origin(&self.hub) {
            return Err("hub needs an https:// origin, or http:// on this Mac.".into());
        }
        plain_absolute(&self.pool, "pool")?;
        plain_absolute(&self.state, "state")?;
        plain_absolute(&self.tokens, "tokens")?;
        if let Some(daemon) = &self.daemon {
            plain_absolute(daemon, "daemon")?;
        }
        let distinct = [&self.pool, &self.state, &self.tokens];
        for (i, a) in distinct.iter().enumerate() {
            for b in &distinct[i + 1..] {
                if a.starts_with(b) || b.starts_with(a) {
                    return Err("pool, state and tokens must be separate folders.".into());
                }
            }
        }
        let l = &self.limits;
        if !(1..=MAX_SLOTS).contains(&l.total) {
            return Err("limits.total must be from 1 to 16.".into());
        }
        if l.ios > MAX_SLOTS || l.android > MAX_SLOTS || l.ios + l.android == 0 {
            return Err(
                "limits.ios and limits.android must be from 0 to 16, and not both 0.".into(),
            );
        }
        if !(1..=MAX_SLOTS).contains(&l.boots) {
            return Err("limits.boots must be from 1 to 16.".into());
        }
        if l.on_demand >= l.total {
            return Err("limits.on_demand must be less than limits.total.".into());
        }
        if l.on_demand_ios > l.ios {
            return Err("limits.on_demand_ios must be from 0 to limits.ios.".into());
        }
        if l.on_demand_android > l.android {
            return Err("limits.on_demand_android must be from 0 to limits.android.".into());
        }
        if l.on_demand_total() >= u32::from(l.total) {
            return Err(
                "limits.on_demand, on_demand_ios and on_demand_android together must be less \
                 than limits.total."
                    .into(),
            );
        }
        if !(1..=100).contains(&l.learn_after) {
            return Err("limits.learn_after must be from 1 to 100.".into());
        }
        if !(1..=20).contains(&l.stalled_factor) {
            return Err("limits.stalled_factor must be from 1 to 20.".into());
        }
        let gb = |value: f64, min: f64, max: f64, field: &str| {
            if value.is_finite() && value >= min && value <= max {
                Ok(())
            } else {
                Err(format!("limits.{field} must be from {min} to {max}."))
            }
        };
        gb(l.reserve_gb, 0.0, 1024.0, "reserve_gb")?;
        gb(l.ios_gb, 0.5, 256.0, "ios_gb")?;
        gb(l.android_gb, 0.5, 256.0, "android_gb")?;
        gb(l.free_disk_gb, 4.0, 100_000.0, "free_disk_gb")?;
        if let Some(bytes) = l.container_disk_bytes
            && !tether_android_host::container::valid_reserve(bytes)
        {
            return Err("limits.container_disk_bytes needs a positive byte count with room for the disk floor.".into());
        }
        if (l.free_memory).is_some_and(|share| !(1..=MOST_FREE_MEMORY).contains(&share)) {
            return Err(format!(
                "limits.free_memory must be from 1 to {MOST_FREE_MEMORY} percent."
            ));
        }
        self.timing()?;
        self.baseline_max_age()?;
        if l.approve.len() > 64
            || l.approve.iter().any(|name| {
                name.is_empty()
                    || name.len() > 64
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
            })
        {
            return Err(
                "limits.approve lists up to 64 tool or action names, such as tap or all.".into(),
            );
        }
        if self.own_worker()
            && (l.offer.iter()).any(|feature| !matches!(feature, Feature::Screen | Feature::Adb))
        {
            return Err(
                "limits.offer can hold only screen and adb here: a worker that is not Tether's own \
                 on a Mac has no files or ports of its device to offer."
                    .into(),
            );
        }
        // A worker has no option for the others: commands and egress come with a device that is
        // deleted after one hold, and what may be saved is in `save`.
        if (l.offer.iter())
            .any(|f| matches!(f, Feature::Commands | Feature::Egress | Feature::Baselines))
        {
            return Err(
                "limits.offer can hold files, ports, screen and adb. Commands and egress need no \
                 word here, and save lists what may be saved."
                    .into(),
            );
        }
        if !save::valid_names(&self.save) {
            return Err(
                "save lists up to 32 names of baselines without a version, such as shop or qa-*. \
                 Names that begin with auto- belong to the automatic recipes."
                    .into(),
            );
        }
        let learning = (self.targets.iter())
            .filter(|target| !target.learn_kinds.is_empty())
            .count();
        if learning > 1 {
            return Err("List learn_kinds once, with every platform to learn.".into());
        }
        if !(1..=usize::from(MAX_SLOTS)).contains(&(self.targets.len() - learning)) {
            return Err("List from 1 to 16 targets, beside one with learn_kinds.".into());
        }
        for (index, target) in self.targets.iter().enumerate() {
            let at = format!("targets[{index}]");
            if !target.learn_kinds.is_empty() {
                let alone = target.baseline.is_empty()
                    && target.platform.is_none()
                    && target.model.is_none()
                    && target.os.is_none()
                    && target.create.is_none()
                    && target.slots.is_none()
                    && target.ready == 0
                    && target.started.is_null()
                    && target.most.is_none()
                    && target.sandbox.is_none();
                if !alone {
                    return Err(format!(
                        "{at} has learn_kinds, so it takes nothing else: a learned kind keeps one \
                         started device."
                    ));
                }
                if (1..target.learn_kinds.len())
                    .any(|n| target.learn_kinds[..n].contains(&target.learn_kinds[n]))
                {
                    return Err(format!("{at}.learn_kinds repeats a platform."));
                }
                continue;
            }
            if let Some(sandbox) = &target.sandbox {
                if sandbox.ports.count() > sandbox::MOST_PORTS {
                    return Err(format!(
                        "{at}.sandbox names more than {} ports together.",
                        sandbox::MOST_PORTS
                    ));
                }
                // The platform of a named baseline is known once the baseline is read.
                let platform =
                    (target.create.as_ref()).map_or(target.platform, |create| create.platform());
                if let Some(platform) = platform {
                    (target.sandboxes(platform)).map_err(|refusal| format!("{at} {refusal}"))?;
                }
            }
            let kind = [
                target.platform.is_some(),
                target.model.is_some(),
                target.os.is_some(),
            ];
            if target.create.is_some() {
                if !target.baseline.is_empty() || kind != [false; 3] {
                    return Err(format!(
                        "{at} has create, so it takes no baseline, platform, model or os. The rules \
                         in create name them."
                    ));
                }
                if target.ready != 0 || !target.started.is_null() || target.most.is_some() {
                    return Err(format!(
                        "{at} has create, so it takes slots and no ready, started or most: its \
                         workers wait without a device."
                    ));
                }
                if !target
                    .slots
                    .is_some_and(|slots| (1..=MAX_SLOTS).contains(&slots))
                {
                    return Err(format!("{at}.slots must be from 1 to 16."));
                }
                if self.targets[..index].iter().any(|t| t.id() == target.id()) {
                    return Err(format!("{at} repeats a create. List the same rules once."));
                }
                if self.serves_either()
                    && (l.ios == 0 || l.android == 0 || l.ios + l.android < l.total)
                {
                    return Err(format!(
                        "{at} makes devices of any platform, so limits.ios and limits.android must \
                         be at least 1 and together no less than limits.total."
                    ));
                }
                continue;
            }
            if target.slots.is_some() {
                return Err(format!(
                    "{at}.slots goes with create. A baseline takes ready."
                ));
            }
            if kind == [false; 3] {
                if target.baseline.is_empty() || target.baseline.len() > 160 {
                    return Err(format!("{at}.baseline needs a baseline such as phone@1."));
                }
            } else if !target.baseline.is_empty() || kind != [true; 3] {
                return Err(format!(
                    "{at} needs either a baseline, or platform, model and os together."
                ));
            } else if target.automatic().is_none() {
                return Err(format!(
                    "{at} needs a model and an os such as iPhone 17 and 27.0, or pixel-9 and 36."
                ));
            }
            if self.targets[..index]
                .iter()
                .any(|t| t.id() == target.id() && t.automatic() == target.automatic())
            {
                return Err(format!("{at} repeats a baseline. List each baseline once."));
            }
            if !(1..=MAX_SLOTS).contains(&target.ready) {
                return Err(format!("{at}.ready must be from 1 to 16."));
            }
            match (&target.started, target.most) {
                (Value::Null, None) => {}
                (Value::Number(n), None)
                    if n.as_u64().is_some_and(|n| n <= target.ready as u64) => {}
                (Value::String(word), Some(most))
                    if word == "learn" && (1..=target.ready).contains(&most) => {}
                (Value::String(word), _) if word == "learn" => {
                    return Err(format!(
                        "{at} with \"started\": \"learn\" needs \"most\" from 1 to ready."
                    ));
                }
                (_, Some(_)) => return Err(format!("{at}.most goes with \"started\": \"learn\".")),
                _ => {
                    return Err(format!(
                        "{at}.started must be a count up to ready, or \"learn\" with \"most\"."
                    ));
                }
            }
        }
        Ok(())
    }

    /// Gives every target that names a kind the automatic recipe for it, from what is installed.
    /// With `create` a missing recipe is made; without it the target gets the name the recipe
    /// will have. A file whose targets all name a baseline asks this Mac nothing.
    pub fn resolve(
        &mut self,
        installed: impl FnOnce() -> Installed,
        create: bool,
    ) -> Result<(), String> {
        if self.targets.iter().all(|t| t.automatic().is_none()) {
            return Ok(());
        }
        let installed = installed();
        for target in &mut self.targets {
            let (Some(platform), Some(model), Some(os)) = (
                target.platform,
                target.model.as_deref(),
                target.os.as_deref(),
            ) else {
                continue;
            };
            let missing = || {
                format!(
                    "No installed runtime or system image fits {model} with {os}. Nothing is downloaded for a target."
                )
            };
            target.baseline = if create {
                auto::recipe(&self.pool, platform, model, os, &installed)?
                    .ok_or_else(missing)?
                    .pin()
            } else {
                match auto::choose(&self.pool, platform, model, os, &installed)?
                    .ok_or_else(missing)?
                {
                    auto::Choice::Made(one) => one.pin(),
                    auto::Choice::New { id, .. } => id,
                }
            };
        }
        for (index, target) in self.targets.iter().enumerate() {
            if self.targets[..index].iter().any(|t| t.id() == target.id()) {
                return Err(format!(
                    "targets[{index}] repeats a baseline. List each baseline once."
                ));
            }
        }
        Ok(())
    }

    pub fn baseline_max_age(&self) -> Result<Option<Duration>, String> {
        self.limits
            .baseline_max_age
            .as_deref()
            .map(|text| age(text, "limits.baseline_max_age"))
            .transpose()
    }

    pub fn timing(&self) -> Result<Timing, String> {
        Ok(Timing {
            idle: duration(&self.limits.idle, "idle", 10, 86_400)?,
            fill_delay: duration(&self.limits.fill_delay, "fill_delay", 0, 3600)?,
            drain_grace: duration(&self.limits.drain_grace, "drain_grace", 0, 86_400)?,
            resume_after: duration(&self.limits.resume_after, "resume_after", 0, 3600)?,
            stalled_after: duration(&self.limits.stalled_after, "stalled_after", 10, 3600)?,
        })
    }

    pub fn slot_dir(&self, slot: u8) -> PathBuf {
        self.state.join("slots").join(slot.to_string())
    }

    /// The state folder the daemon of one slot locks and keeps its guest in.
    pub fn daemon_state(&self, slot: u8) -> PathBuf {
        self.slot_dir(slot).join("daemon")
    }

    pub fn token_file(&self, slot: u8) -> PathBuf {
        self.tokens.join(slot.to_string())
    }

    pub fn daemon_program(&self) -> PathBuf {
        self.daemon.clone().unwrap_or_else(default_program)
    }

    /// Whether the workers are `tether-fleet worker serve` and not `tether serve`: always on a
    /// machine that is not a Mac, and on a Mac when `daemon` names `tether-fleet`.
    pub fn own_worker(&self) -> bool {
        !cfg!(target_os = "macos")
            || self.daemon_program().file_name() == Some(std::ffi::OsStr::new(OWN_PROGRAM))
    }

    /// Whether these workers can run devices of `platform`, or the rest of a sentence about a
    /// baseline that says why not.
    pub fn serves(&self, platform: Platform) -> Result<(), &'static str> {
        if platform == Platform::Ios && self.own_worker() {
            Err(
                "is a baseline for iOS simulators, which need a Mac. These workers serve Android \
                 emulators.",
            )
        } else {
            Ok(())
        }
    }

    /// Whether a target makes devices of either platform, on the same slots.
    pub fn serves_either(&self) -> bool {
        (self.targets.iter())
            .filter_map(|target| target.create.as_ref())
            .any(|create| create.platform().is_none())
    }

    /// The same for a target with `create`: only the daemon of a Mac makes devices on demand.
    pub fn creates(&self) -> Result<(), &'static str> {
        if self.own_worker() {
            Err("has create, which needs the tether command of a Mac to make devices.")
        } else {
            Ok(())
        }
    }

    /// Whether these workers can put a simulator into a sandbox, when a target asks for it.
    pub fn sandboxes(&self) -> Result<(), &'static str> {
        if self.own_worker() && self.targets.iter().any(|target| target.sandbox.is_some()) {
            Err("sandbox is for iOS simulators, which need the tether command of a Mac.")
        } else {
            Ok(())
        }
    }

    /// Whether these workers can run every platform the file learns kinds of.
    pub fn learns(&self) -> Result<(), &'static str> {
        if self.own_worker() && self.learn_kinds.contains(&Platform::Ios) {
            Err("learn_kinds names ios, but iOS simulators need the tether command of a Mac.")
        } else {
            Ok(())
        }
    }

    /// The most devices of a platform.
    pub fn limit(&self, platform: Platform) -> u8 {
        match platform {
            Platform::Ios => self.limits.ios,
            Platform::Android => self.limits.android,
        }
    }

    /// Whether these workers can keep a held device for the supervisor to save, when the file
    /// allows it.
    pub fn saves(&self) -> Result<(), &'static str> {
        if self.own_worker() && !self.save.is_empty() {
            Err("save needs the tether command of a Mac: these workers cannot save a held device.")
        } else {
            Ok(())
        }
    }
}

const OWN_PROGRAM: &str = "tether-fleet";

/// The program next to this one that runs a worker on this system.
pub fn default_program() -> PathBuf {
    let name = if cfg!(target_os = "macos") {
        "tether"
    } else {
        OWN_PROGRAM
    };
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join(name)))
        .unwrap_or_else(|| Path::new("/usr/local/bin").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(targets: Value, limits: Value) -> Result<WorkersFile, String> {
        let value = json!({"version":1,"hub":"https://hub.example.com","pool":"/Users/someone/pool",
            "state":"/Users/someone/state","tokens":"/Users/someone/tokens","limits":limits,"targets":targets});
        let file: WorkersFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
        file.validate()?;
        Ok(file)
    }

    #[test]
    fn targets_need_a_started_count_or_a_learned_one_with_a_ceiling() {
        let ok = file(
            json!([{"baseline":"phone@1","ready":2,"started":1},
            {"baseline":"pixel@1","ready":2,"started":"learn","most":2}]),
            json!({}),
        )
        .unwrap();
        assert_eq!(ok.targets[0].started(), Started::Count(1));
        assert_eq!(ok.targets[1].started(), Started::Learn { most: 2 });
        for bad in [
            json!([{"baseline":"phone@1","ready":1,"started":2}]),
            json!([{"baseline":"phone@1","ready":1,"started":"learn"}]),
            json!([{"baseline":"phone@1","ready":1,"started":1,"most":1}]),
            json!([{"baseline":"phone@1","ready":0}]),
            json!([{"baseline":"phone@1","ready":1},{"baseline":"phone@1#abc","ready":1}]),
            json!([{"baseline":"phone@1","ready":1,"surprise":true}]),
            json!([]),
        ] {
            assert!(file(bad.clone(), json!({})).is_err(), "{bad}");
        }
    }

    #[test]
    fn slots_for_either_platform_need_a_place_for_each() {
        let targets = json!([{"create":{"platform":"any","models":["*"],"os":["*"]},"slots":3}]);
        let ok = file(targets.clone(), json!({"total":3,"ios":3,"android":2})).unwrap();
        assert!(ok.serves_either());
        assert_eq!(ok.targets[0].create.as_ref().unwrap().platform(), None);
        assert!(ok.targets[0].id().starts_with("create-any-"));
        for bad in [
            json!({"total":3,"ios":3,"android":0}),
            json!({"total":3,"ios":1,"android":1}),
        ] {
            let said = file(targets.clone(), bad).unwrap_err();
            assert!(said.contains("devices of any platform"), "{said}");
        }
        let one = json!([{"create":{"platform":"ios","models":["*"],"os":["*"]},"slots":3}]);
        assert!(!file(one, json!({"android":0})).unwrap().serves_either());
    }

    #[test]
    fn simulators_are_for_the_workers_of_a_mac() {
        let mut file = file(json!([{"baseline":"phone@1","ready":1}]), json!({})).unwrap();
        file.daemon = Some("/usr/local/bin/tether-fleet".into());
        assert!(file.own_worker());
        assert!(file.serves(Platform::Android).is_ok());
        assert!(
            file.serves(Platform::Ios)
                .unwrap_err()
                .contains("need a Mac")
        );
        file.daemon = Some("/usr/local/bin/tether".into());
        assert_eq!(file.own_worker(), !cfg!(target_os = "macos"));
        assert_eq!(
            file.serves(Platform::Ios).is_ok(),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn a_worker_without_a_mac_offers_the_screen_and_adb_and_nothing_else() {
        let with = |program: &str, offer: Value| {
            let value = json!({"version":1,"hub":"https://hub.example.com","pool":"/srv/pool",
                "state":"/srv/state","tokens":"/srv/tokens","daemon":program,
                "limits":{"offer":offer},"targets":[{"baseline":"pixel@1","ready":1}]});
            let file: WorkersFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
            file.validate().map(|()| file.limits.offer)
        };
        let own = "/usr/local/bin/tether-fleet";
        assert_eq!(
            with(own, json!(["screen", "adb"])),
            Ok(vec![Feature::Screen, Feature::Adb])
        );
        for feature in ["files", "ports"] {
            let refused = with(own, json!(["adb", feature])).unwrap_err();
            assert!(refused.contains("limits.offer"), "{refused}");
        }
        assert!(with(own, json!(["shell"])).is_err());
        let tether = "/usr/local/bin/tether";
        let all = with(tether, json!(["files", "ports", "screen", "adb"]));
        assert_eq!(all.is_ok(), cfg!(target_os = "macos"));
        for feature in ["commands", "egress", "baselines"] {
            let refused = with(tether, json!([feature])).unwrap_err();
            assert!(refused.contains("limits.offer"), "{refused}");
        }
    }

    #[test]
    fn a_target_names_a_baseline_or_a_kind_of_device_completely() {
        let ok = file(
            json!([{"platform":"ios","model":"iPhone 17","os":"27.1","ready":1},
            {"baseline":"shop@2","ready":1}]),
            json!({"baseline_max_age":"30d"}),
        )
        .unwrap();
        assert_eq!(
            ok.targets[0].automatic().as_deref(),
            Some("auto-iphone-17-27-1")
        );
        assert_eq!(ok.targets[1].automatic(), None);
        assert!(ok.targets[1].uses("shop@2"));
        assert!(!ok.targets[1].uses("shop@1"));
        assert_eq!(
            ok.baseline_max_age().unwrap(),
            Some(Duration::from_secs(30 * 24 * 3600))
        );
        for bad in [
            json!([{"ready":1}]),
            json!([{"platform":"ios","model":"iPhone 17","ready":1}]),
            json!([{"model":"iPhone 17","os":"27.1","ready":1}]),
            json!([{"baseline":"shop@2","platform":"ios","model":"iPhone 17","os":"27.1","ready":1}]),
        ] {
            assert!(file(bad.clone(), json!({})).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_target_can_name_what_its_workers_may_make() {
        let phones = json!({"platform":"ios","models":["apple/iphone-17*"],"os":["26.*"]});
        let ok = file(
            json!([{"create": phones, "slots": 2}, {"baseline":"phone@1","ready":1}]),
            json!({}),
        )
        .unwrap();
        let target = &ok.targets[0];
        assert_eq!((target.wanted(), ok.targets[1].wanted()), (2, 1));
        assert_eq!(target.started(), Started::Count(0));
        let Source::Create(text) = target.source() else {
            panic!("{:?}", target.source());
        };
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), phones);
        assert!(target.id().starts_with("create-ios-") && target.id() == target.recipe());
        assert!(!target.uses("phone@1"));
        // Other rules are another target, so a worker with the old ones is not kept.
        let other = json!({"platform":"ios","models":["apple/iphone-17*"],"os":["27.*"]});
        let changed = file(json!([{"create": other, "slots": 2}]), json!({})).unwrap();
        assert_ne!(changed.targets[0].id(), target.id());
        // The file reads back as it was.
        let again = serde_json::to_value(&ok).unwrap();
        assert_eq!(again["targets"][0]["create"], phones);
        for bad in [
            json!([{"create": phones}]),
            json!([{"create": phones, "slots": 0}]),
            json!([{"create": phones, "slots": 17}]),
            json!([{"create": phones, "slots": 1, "ready": 1}]),
            json!([{"create": phones, "slots": 1, "started": 1}]),
            json!([{"create": phones, "slots": 1, "baseline": "phone@1"}]),
            json!([{"create": phones, "slots": 1, "platform": "ios"}]),
            json!([{"create": phones, "slots": 1}, {"create": phones, "slots": 1}]),
            json!([{"create": {"platform":"ios","models":["*"]}, "slots": 1}]),
            json!([{"create": {"platform":"ios","models":["iPhone 17"],"os":["*"]}, "slots": 1}]),
            json!([{"baseline":"phone@1", "slots": 1}]),
            json!([{"baseline":"phone@1", "ready": 1, "slots": 1}]),
        ] {
            assert!(file(bad.clone(), json!({})).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_target_of_simulators_can_ask_for_a_sandbox_and_name_its_ports() {
        let with = |sandbox: Value| {
            file(
                json!([{"baseline":"phone@1","ready":1,"sandbox":sandbox}]),
                json!({}),
            )
        };
        let plain = with(json!(false)).unwrap();
        assert_eq!(plain.targets[0].sandbox, None);
        assert_eq!(plain.targets[0].recipe(), "phone@1");
        assert!(!serde_json::to_string(&plain).unwrap().contains("sandbox"));
        let on = with(json!(true)).unwrap();
        assert_eq!(on.targets[0].sandbox, Some(Sandbox::default()));
        assert_eq!(on.targets[0].id(), "phone@1");
        assert_eq!(
            serde_json::to_value(&on).unwrap()["targets"][0]["sandbox"],
            true
        );
        let ports = json!({"ports":[8081,"3000-3010"]});
        let open = with(ports.clone()).unwrap();
        let sandbox = open.targets[0].sandbox.as_ref().unwrap();
        assert!(sandbox.ports.contains(3005) && !sandbox.ports.contains(3011));
        assert_eq!(sandbox.list(), "8081,3000-3010");
        assert_eq!(
            serde_json::to_value(&open).unwrap()["targets"][0]["sandbox"],
            ports
        );
        // Each is another device, so a worker with the setting of before is not kept.
        let names = [&plain, &on, &open].map(|file| file.targets[0].recipe().into_owned());
        assert!(names[0] != names[1] && names[1] != names[2]);

        for bad in [
            json!("yes"),
            json!(8081),
            json!([8081]),
            json!({}),
            json!({"ports":[80]}),
            json!({"ports":["3000-2000"]}),
            json!({"ports":[8081],"files":true}),
            json!({"ports": vec![8081; 33]}),
            json!({"ports":["3000-4100"]}),
        ] {
            assert!(with(bad.clone()).is_err(), "{bad}");
        }
        let target = |more: Value| {
            let mut target = json!({"ready":1,"sandbox":true});
            (target.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
            file(json!([target]), json!({}))
        };
        assert!(target(json!({"platform":"ios","model":"iPhone 17","os":"27.0"})).is_ok());
        let said = target(json!({"platform":"android","model":"pixel-9","os":"36"})).unwrap_err();
        assert!(said.contains("for iOS simulators"), "{said}");
        let makes = |platform: &str| {
            let rules = json!({"platform":platform,"models":["*"],"os":["*"]});
            file(
                json!([{"create":rules,"slots":3,"sandbox":true}]),
                json!({"total":3}),
            )
        };
        assert!(makes("ios").is_ok() && makes("any").is_ok() && makes("android").is_err());
        assert!(
            file(
                json!([{"baseline":"phone@1","ready":1},{"learn_kinds":["ios"],"sandbox":true}]),
                json!({})
            )
            .is_err()
        );
        // The platform of a named baseline shows later, and so does who starts the workers.
        assert!(on.targets[0].sandboxes(Platform::Android).is_err());
        assert!(plain.targets[0].sandboxes(Platform::Android).is_ok());
        let mut foreign = on.clone();
        foreign.daemon = Some("/usr/local/bin/tether-fleet".into());
        assert!(foreign.sandboxes().is_err());
    }

    #[test]
    fn one_target_can_say_which_platforms_learn_their_kinds() {
        let phone = json!({"baseline":"phone@1","ready":1});
        let both = json!({"learn_kinds":["ios","android"]});
        let mut ok = file(json!([both, phone]), json!({})).unwrap();
        // The file reads back as it was.
        assert_eq!(
            serde_json::to_value(&ok).unwrap()["targets"][0]["learn_kinds"],
            both["learn_kinds"]
        );
        ok.take_learning();
        assert_eq!(ok.learn_kinds, [Platform::Ios, Platform::Android]);
        assert_eq!(ok.targets.len(), 1);
        assert_eq!(ok.targets[0].id(), "phone@1");
        ok.daemon = Some("/usr/local/bin/tether-fleet".into());
        assert!(ok.learns().is_err());
        ok.learn_kinds = vec![Platform::Android];
        assert!(ok.learns().is_ok());
        // It takes no place of the 16.
        let mut many = (1..=16)
            .map(|n| json!({"baseline":format!("phone@{n}"),"ready":1}))
            .collect::<Vec<_>>();
        many.push(both.clone());
        assert!(file(json!(many), json!({})).is_ok());
        for bad in [
            json!([both]),
            json!([phone, both, {"learn_kinds":["ios"]}]),
            json!([phone, {"learn_kinds":["ios","ios"]}]),
            json!([phone, {"learn_kinds":[]}]),
            json!([phone, {"learn_kinds":["watchos"]}]),
            json!([phone, {"learn_kinds":true}]),
            json!([phone, {"learn_kinds":["ios"],"ready":1}]),
            json!([phone, {"learn_kinds":["ios"],"started":1}]),
            json!([{"baseline":"phone@1","ready":1,"learn_kinds":["ios"]}]),
            json!([phone, {"baseline":"pad@1","ready":1,"learned":true}]),
        ] {
            assert!(file(bad.clone(), json!({})).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_file_allows_saving_held_devices_under_listed_names_alone() {
        let with = |save: Value| {
            let value = json!({"version":1,"hub":"https://hub.example.com",
                "pool":"/Users/someone/pool","state":"/Users/someone/state",
                "tokens":"/Users/someone/tokens","save":save,
                "targets":[{"baseline":"phone@1","ready":1}]});
            let file: WorkersFile = serde_json::from_value(value).map_err(|e| e.to_string())?;
            file.validate().map(|()| file)
        };
        let mut file = with(json!(["shop", "qa-*"])).unwrap();
        assert_eq!(file.save, ["shop", "qa-*"]);
        for bad in [
            json!(["shop@1"]),
            json!(["Shop"]),
            json!(["auto-iphone-17-27-0"]),
            json!("shop"),
        ] {
            assert!(with(bad.clone()).is_err(), "{bad}");
        }
        file.daemon = Some("/usr/local/bin/tether-fleet".into());
        assert!(file.saves().is_err());
        file.save.clear();
        assert!(file.saves().is_ok());
        assert!(!serde_json::to_string(&file).unwrap().contains("save"));
    }

    #[test]
    fn the_hub_removes_and_updates_nothing_unless_the_file_says_so() {
        let read = |more: Value| {
            let mut value = json!({"version":1,"hub":"https://hub.example.com",
                "pool":"/Users/someone/pool","state":"/Users/someone/state",
                "tokens":"/Users/someone/tokens","targets":[{"baseline":"phone@1","ready":1}]});
            (value.as_object_mut().unwrap()).extend(more.as_object().unwrap().clone());
            serde_json::from_value::<WorkersFile>(value)
        };
        let silent = read(json!({})).unwrap();
        assert!(!silent.remote_remove && !silent.hub_updates);
        let written = serde_json::to_string(&silent).unwrap();
        assert!(!written.contains("remote_remove") && !written.contains("hub_updates"));
        assert!(read(json!({"remote_remove": true})).unwrap().remote_remove);
        assert!(read(json!({"remote_remove": "yes"})).is_err());
        assert!(read(json!({"hub_updates": true})).unwrap().hub_updates);
        assert!(read(json!({"hub_updates": "0.8.0"})).is_err());
    }

    #[test]
    fn an_age_is_a_whole_number_of_days_or_hours() {
        assert_eq!(age("12h", "x").unwrap(), Duration::from_secs(12 * 3600));
        assert_eq!(age("3650d", "x").unwrap().as_secs(), 3650 * 24 * 3600);
        for bad in [
            "",
            "d",
            "30",
            "0d",
            "3651d",
            "-1d",
            "1.5d",
            "30m",
            "99999999d",
            "1é",
        ] {
            assert!(age(bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn limits_are_bounded_and_durations_checked() {
        let one = json!([{"baseline":"phone@1","ready":1}]);
        for bad in [
            json!({"total":0}),
            json!({"total":17}),
            json!({"ios":17}),
            json!({"on_demand":3}),
            json!({"boots":0}),
            json!({"free_disk_gb":1}),
            json!({"container_disk_bytes":0}),
            json!({"container_disk_bytes":u64::MAX}),
            json!({"container_disk_bytes":-1}),
            json!({"free_memory":0}),
            json!({"free_memory":91}),
            json!({"pressure":"warning"}),
            json!({"idle":"5s"}),
            json!({"fill_delay":"10"}),
            json!({"approve":["tap tap"]}),
            json!({"unknown":1}),
        ] {
            assert!(file(one.clone(), bad.clone()).is_err(), "{bad}");
        }
        let timing = file(one, json!({"idle":"2m","fill_delay":"0s"}))
            .unwrap()
            .timing()
            .unwrap();
        assert_eq!(timing.idle, Duration::from_secs(120));
        assert_eq!(timing.fill_delay, Duration::ZERO);
    }

    #[test]
    fn the_hub_must_be_https_or_loopback() {
        for hub in [
            "http://hub.example.com",
            "ftp://x",
            "https://user@hub.example.com",
            "https:// x",
            "http://127.0.0.1.example.com",
            "http://localhost.example.com",
            "http://127.0.0.1:8080.example.com",
            "http://[::1].example.com",
            "https://hub.example.com/path",
            "https://hub.example.com/",
            "https://hub.example.com?x=1",
            "https://hub.example.com#x",
            "http://127.0.0.1@example.com",
        ] {
            assert!(!hub_origin(hub), "{hub}");
        }
        for hub in [
            "https://hub.example.com",
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://[::1]:9",
            "https://hub.example.com:8443",
        ] {
            assert!(hub_origin(hub), "{hub}");
        }
    }

    #[test]
    fn a_file_without_the_newer_limits_keeps_what_was_fixed_before() {
        let file = file(json!([{"baseline":"phone@1","ready":1}]), json!({})).unwrap();
        let l = &file.limits;
        assert_eq!((l.on_demand_ios, l.on_demand_android), (0, 0));
        assert_eq!((l.learn_after, l.stalled_factor), (3, 3));
        assert_eq!((l.pressure, l.free_memory), (None, None));
        assert_eq!(l.pressure_limit(), PressureLimit::Warn);
        let written = serde_json::to_string(l).unwrap();
        assert!(!written.contains("pressure") && !written.contains("free_memory"));
        let timing = file.timing().unwrap();
        assert_eq!(timing.resume_after, Duration::from_secs(60));
        assert_eq!(timing.stalled_after, Duration::from_secs(120));
    }

    #[test]
    fn a_pressure_limit_is_reached_from_its_level_on() {
        for (word, reached) in [
            ("off", [false, false, false]),
            ("warn", [false, true, true]),
            ("critical", [false, false, true]),
        ] {
            let limit = PressureLimit::parse(word).unwrap();
            assert_eq!([1, 2, 4].map(|level| limit.reached(level)), reached);
            let read: PressureLimit = serde_json::from_value(json!(word)).unwrap();
            assert_eq!((read, limit.word()), (limit, word));
        }
        assert_eq!(PressureLimit::parse("warning"), None);
    }

    #[test]
    fn each_newer_limit_has_its_range() {
        let one = json!([{"baseline":"phone@1","ready":1}]);
        let ok = |limits: Value| file(one.clone(), limits).is_ok();
        for (field, good, bad) in [
            (
                "learn_after",
                [json!(1), json!(100)],
                [json!(0), json!(101)],
            ),
            ("on_demand_ios", [json!(0), json!(2)], [json!(3), json!(-1)]),
            (
                "on_demand_android",
                [json!(0), json!(2)],
                [json!(3), json!(-1)],
            ),
            (
                "resume_after",
                [json!("0s"), json!("1h")],
                [json!("2h"), json!(60)],
            ),
            (
                "stalled_after",
                [json!("10s"), json!("1h")],
                [json!("9s"), json!("61m")],
            ),
            (
                "stalled_factor",
                [json!(1), json!(20)],
                [json!(0), json!(21)],
            ),
        ] {
            // Room for every good value: two slots of each platform and one more.
            let limits = |value: &Value| json!({"total": 3, "ios": 2, "android": 2, field: value});
            for value in &good {
                assert!(ok(limits(value)), "{field} {value}");
            }
            for value in &bad {
                assert!(!ok(limits(value)), "{field} {value}");
            }
        }
        // Each within its platform's limit, but together they leave no slot.
        assert!(!ok(
            json!({"total":3,"on_demand":1,"on_demand_ios":1,"on_demand_android":1})
        ));
        assert!(ok(
            json!({"total":4,"on_demand":1,"on_demand_ios":1,"on_demand_android":1})
        ));
    }
}
