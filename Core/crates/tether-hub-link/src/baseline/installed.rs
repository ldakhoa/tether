//! What this Mac has installed now, and whether a baseline still fits it.
//!
//! Nothing here downloads, repairs or saves anything: a stale baseline is reported with its
//! reason, and a person decides.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Baseline, Platform, auto};
use crate::creation::Rules;
use crate::device_traits::{ModelSource, model_key};

const SIMCTL_LIMIT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT: u64 = 8 << 20;
/// The reduced service tiers and the first iOS version that offers them.
const TIERS: [&str; 2] = ["lean", "slim"];
const FIRST_WITH_TIERS: [u32; 2] = [18, 5];

/// Why a baseline no longer fits this Mac.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stale {
    /// The iOS runtime or Android system image is not installed.
    RuntimeMissing,
    /// It is installed in another build or revision than the one the device was saved with.
    RuntimeChanged,
    /// The service tier the device was prepared with is no longer offered.
    TierMissing,
    /// It is older than the age the operator allows.
    TooOld,
    /// A later version of Tether named the reason.
    #[serde(other)]
    Unknown,
}

impl Stale {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RuntimeMissing => "runtime_missing",
            Self::RuntimeChanged => "runtime_changed",
            Self::TierMissing => "tier_missing",
            Self::TooOld => "too_old",
            Self::Unknown => "unknown",
        }
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Self::RuntimeMissing => {
                "Its runtime or system image is not installed, so no worker can start it."
            }
            Self::RuntimeChanged => {
                "It was saved with another build of its runtime or system image. Prepare a new version."
            }
            Self::TierMissing => "Its service tier is no longer offered. Prepare a new version.",
            Self::TooOld => "It is older than you allow. Prepare a new version.",
            Self::Unknown => "It is stale for a reason this version does not know.",
        }
    }

    /// Only a missing runtime keeps a worker from starting; the other reasons are warnings.
    pub fn blocks(self) -> bool {
        self == Self::RuntimeMissing
    }
}

/// The installed iOS runtimes and Android system images with their builds.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Installed {
    /// `None` when this machine could not be asked.
    ios: Option<BTreeMap<String, Runtime>>,
    /// The Android SDK, when there is one.
    sdk: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Runtime {
    build: String,
    version: String,
    /// The name and identifier of each device type it runs.
    types: Vec<(String, String)>,
}

fn runtimes(output: &str) -> Option<BTreeMap<String, Runtime>> {
    let data: Value = serde_json::from_str(output).ok()?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(
        data["runtimes"]
            .as_array()?
            .iter()
            .filter(|runtime| runtime["isAvailable"] == true)
            .filter_map(|runtime| {
                let types = runtime["supportedDeviceTypes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|kind| Some((text(&kind["name"])?, text(&kind["identifier"])?)))
                    .collect();
                Some((
                    text(&runtime["identifier"])?,
                    Runtime {
                        build: text(&runtime["buildversion"])?,
                        version: text(&runtime["version"])?,
                        types,
                    },
                ))
            })
            .collect(),
    )
}

/// Runs one command for a limited time and returns its output.
fn output(command: &mut Command, limit: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        pipe.take(OUTPUT_LIMIT).read_to_string(&mut text).ok()?;
        Some(text)
    });
    let began = Instant::now();
    let done = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if began.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let text = reader.join().ok().flatten()?;
    done.then_some(text)
}

impl Installed {
    /// Asks this Mac. Off a Mac there are no simulator runtimes and only the Android SDK counts.
    pub fn read(sdk: Option<PathBuf>) -> Self {
        let ios = if cfg!(target_os = "macos") {
            output(
                Command::new("/usr/bin/xcrun").args(["simctl", "list", "-j", "runtimes"]),
                SIMCTL_LIMIT,
            )
            .as_deref()
            .and_then(runtimes)
        } else {
            None
        };
        Self { ios, sdk }
    }

    /// For tests and for a caller that already has the lists.
    pub fn from_parts(runtimes_json: Option<&str>, sdk: Option<PathBuf>) -> Self {
        Self {
            ios: runtimes_json.and_then(runtimes),
            sdk,
        }
    }

    /// The build of `image` as installed now. The outer `None` means it could not be asked.
    fn build(&self, platform: Platform, image: &str) -> Option<Option<String>> {
        match platform {
            Platform::Ios => Some(self.ios.as_ref()?.get(image).map(|r| r.build.clone())),
            // The engine has it or not, and the worker asks before it starts.
            Platform::Android if image.starts_with(super::CONTAINER) => None,
            Platform::Android => Some(revision(self.sdk.as_deref()?, image)),
        }
    }

    /// The installed build of a baseline's runtime or image.
    pub fn build_of(&self, baseline: &Baseline) -> Option<String> {
        let (_, image) = baseline.model_and_image();
        self.build(baseline.platform(), image).flatten()
    }

    /// A private preparation needs the Android disk and a revision the package actually names.
    pub fn preparation_build(&self, baseline: &Baseline) -> Option<String> {
        match baseline.platform() {
            Platform::Ios => self.build_of(baseline),
            Platform::Android => {
                preparation_revision(self.sdk.as_deref()?, baseline.model_and_image().1)
            }
        }
    }

    /// Why `baseline` is stale on this Mac at `now` (seconds since 1970), if it is.
    pub fn stale(&self, baseline: &Baseline, max_age: Option<Duration>, now: u64) -> Option<Stale> {
        let (_, image) = baseline.model_and_image();
        let installed = self.build(baseline.platform(), image);
        if matches!(installed, Some(None)) {
            return Some(Stale::RuntimeMissing);
        }
        let saved = baseline.image()?;
        if let Some(Some(build)) = installed
            && build != saved.build
        {
            return Some(Stale::RuntimeChanged);
        }
        if let Some(tier) = saved.tier.as_deref() {
            let version = self.ios.as_ref().and_then(|ios| ios.get(image));
            let offers = version.is_none_or(|r| {
                auto::numbers(&r.version).is_some_and(|v| v.as_slice() >= &FIRST_WITH_TIERS[..])
            });
            if !TIERS.contains(&tier) || !offers {
                return Some(Stale::TierMissing);
            }
        }
        let age = Duration::from_secs(now.saturating_sub(saved.created_at));
        max_age
            .is_some_and(|limit| age > limit)
            .then_some(Stale::TooOld)
    }

    /// The spec of an installed simulator kind: `model` as people name it ("iPhone 17 Pro") and
    /// `os` as a version or the start of one ("27", "27.0"). The newest runtime that fits.
    pub fn simulator_spec(&self, model: &str, os: &str) -> Option<String> {
        self.matching_runtimes(os)
            .filter_map(|(id, runtime)| {
                let (_, kind) = runtime
                    .types
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(model.trim()))?;
                Some((auto::numbers(&runtime.version)?, format!("{kind}@{id}")))
            })
            .max()
            .map(|(_, spec)| spec)
    }

    fn matching_runtimes<'a>(
        &'a self,
        os: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a Runtime)> {
        self.ios
            .iter()
            .flatten()
            .filter(|(id, _)| id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-"))
            .filter(move |(_, runtime)| auto::fits(&runtime.version, os))
    }

    /// A person preparing a device needs a single matching image. Do not apply the preference
    /// order of an automatically replenished worker to the state they are about to save.
    pub(super) fn preparation_spec(
        &self,
        platform: Platform,
        model: &str,
        os: &str,
        tag: Option<&str>,
    ) -> Result<String, &'static str> {
        const MISSING: &str = "No installed runtime or native image fits this device and OS.";
        if platform == Platform::Ios {
            if tag.is_some() {
                return Err("--image-tag applies only to an Android emulator.");
            }
            let mut choices = self
                .matching_runtimes(os)
                .flat_map(|(id, runtime)| {
                    runtime
                        .types
                        .iter()
                        .filter(move |(name, _)| name.eq_ignore_ascii_case(model.trim()))
                        .filter_map(move |(_, kind)| {
                            Some((auto::numbers(&runtime.version)?, format!("{kind}@{id}")))
                        })
                })
                .collect::<BTreeSet<_>>();
            let (version, spec) = choices.pop_last().ok_or(MISSING)?;
            if choices.last().is_some_and(|(other, _)| *other == version) {
                return Err(
                    "Several simulator types fit this model and OS. Use --from with an exact recipe.",
                );
            }
            return Ok(spec);
        }
        let sdk = self
            .sdk
            .as_deref()
            .filter(|sdk| sdk.join("emulator/emulator").is_file())
            .ok_or(MISSING)?;
        let api = os
            .parse::<u16>()
            .ok()
            .filter(|level| (1..=999).contains(level) && level.to_string() == os)
            .ok_or("Give --os the Android API level, for example 36.")?;
        let abi = native_abi().ok_or(MISSING)?;
        let profile = model.trim().to_ascii_lowercase().replace(' ', "-");
        if profile == "phone-live" {
            return Err("The phone-live profile needs a Linux emulator worker.");
        }
        let mut images = [
            "google_apis",
            "google_apis_playstore",
            "default",
            "google_atd",
            "aosp_atd",
        ]
        .into_iter()
        .filter(|name| tag.is_none_or(|tag| *name == tag))
        .map(|tag| format!("system-images/android-{api}/{tag}/{abi}/"))
        .filter(|image| sdk.join(image).join("system.img").is_file());
        let image = images.next().ok_or(MISSING)?;
        if images.next().is_some() {
            return Err("Several installed Android images fit. Choose one with --image-tag.");
        }
        if preparation_revision(sdk, &image).is_none() {
            return Err("Cannot confirm Pkg.Revision of this Android system image.");
        }
        Ok(format!("{profile}@{image}"))
    }

    /// The name and the system version of the simulator kind `key` stands for
    /// ([`crate::device_traits::model_key`]): with exactly the version `os`, or the newest.
    pub(super) fn simulator_kind(&self, key: &str, os: Option<&str>) -> Option<(String, String)> {
        let exact = |version: &str| {
            let mut numbers = auto::numbers(version)?;
            numbers.resize(3, 0);
            Some(numbers)
        };
        let wanted = match os {
            Some(os) => Some(exact(os)?),
            None => None,
        };
        self.ios
            .as_ref()?
            .iter()
            .filter(|(id, _)| id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-"))
            .filter_map(|(_, runtime)| {
                let version = exact(&runtime.version)?;
                let (name, _) = runtime.types.iter().find(|(_, kind)| {
                    model_key(ModelSource::SimulatorType(kind)).as_deref() == Some(key)
                })?;
                (wanted.as_ref().is_none_or(|wanted| *wanted == version))
                    .then(|| (version, name.clone(), runtime.version.clone()))
            })
            .max()
            .map(|(_, name, version)| (name, version))
    }

    /// Whether anything installed fits `rules`. `None` when this machine could not be asked, and
    /// where Android is allowed too, whose profiles only the worker reads.
    pub fn could_make(&self, rules: &Rules) -> Option<bool> {
        if rules.android() {
            return None;
        }
        let mut all = self.ios.as_ref()?.iter();
        Some(all.any(|(id, runtime)| {
            id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-")
                && runtime.types.iter().any(|(_, kind)| {
                    model_key(ModelSource::SimulatorType(kind))
                        .is_some_and(|key| rules.allow_kind(&key, &runtime.version))
                })
        }))
    }

    /// The iOS versions installed here, oldest first, each with the names of the iPhones and iPads
    /// it runs. None when this machine could not be asked.
    pub fn simulators(&self) -> Option<Vec<(String, Vec<String>)>> {
        let mut found: Vec<_> = (self.ios.as_ref()?.iter())
            .filter(|(id, _)| id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-"))
            .map(|(_, runtime)| {
                let names = runtime.types.iter().map(|(name, _)| name.clone()).collect();
                (runtime.version.clone(), names)
            })
            .filter(|(_, names): &(String, Vec<String>)| !names.is_empty())
            .collect();
        found.sort_by_key(|(version, _)| auto::numbers(version));
        Some(found)
    }

    /// The API levels of the Android system images installed here that this machine's own
    /// processor runs, lowest first. None without the emulator that starts them.
    pub fn emulators(&self) -> Vec<u32> {
        let Some(sdk) = &self.sdk else {
            return Vec::new();
        };
        if !sdk.join("emulator/emulator").is_file() {
            return Vec::new();
        }
        let mut levels: Vec<u32> = std::fs::read_dir(sdk.join("system-images"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let level = name.to_str()?.strip_prefix("android-")?;
                self.emulator_spec("phone", level)?;
                level.parse().ok()
            })
            .collect();
        levels.sort_unstable();
        levels
    }

    /// The spec of an installed Android kind: `profile` as recipes name it ("pixel-9") and `api`
    /// as the API level.
    pub fn emulator_spec(&self, profile: &str, api: &str) -> Option<String> {
        auto::numbers(api).filter(|n| n.len() == 1)?;
        let abi = native_abi()?;
        let sdk = self.sdk.as_deref()?;
        ["google_apis", "google_apis_playstore", "default"]
            .iter()
            .map(|tag| format!("system-images/android-{api}/{tag}/{abi}/"))
            .find(|image| revision(sdk, image).is_some())
            .map(|image| format!("{}@{image}", auto::slug(profile)))
    }
}

fn native_abi() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("arm64-v8a"),
        "x86_64" => Some("x86_64"),
        _ => None,
    }
}

fn revisions(text: &str) -> impl Iterator<Item = String> + '_ {
    text.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "Pkg.Revision").then(|| value.trim().replace(' ', "-"))
    })
}

/// Inventory has always treated an omitted revision as 1, even without a local disk.
fn revision(sdk: &Path, image: &str) -> Option<String> {
    let text = std::fs::read_to_string(sdk.join(image).join("source.properties")).ok()?;
    Some(
        revisions(&text)
            .next()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "1".into()),
    )
}

fn preparation_revision(sdk: &Path, image: &str) -> Option<String> {
    let folder = sdk.join(image);
    let disk = folder.join("system.img").metadata().ok()?;
    if !disk.is_file() || disk.len() == 0 {
        return None;
    }
    let text = std::fs::read_to_string(folder.join("source.properties")).ok()?;
    let mut found = revisions(&text);
    let build = found.next()?;
    (!build.is_empty() && found.next().is_none()).then_some(build)
}

#[cfg(test)]
mod tests {
    use super::super::{Hardware, Kind};
    use super::*;

    const RUNTIMES: &str = r#"{"runtimes":[
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-27-0","isAvailable":true,"version":"27.0",
         "buildversion":"24A1","supportedDeviceTypes":[{"name":"iPhone 17","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17"}]},
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-27-10","isAvailable":true,"version":"27.10",
         "buildversion":"24K1","supportedDeviceTypes":[{"name":"iPhone 17","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17"}]},
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-18-0","isAvailable":true,"version":"18.0",
         "buildversion":"22A1","supportedDeviceTypes":[]},
        {"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-0","isAvailable":false,"version":"26.0",
         "buildversion":"23A1","supportedDeviceTypes":[]}]}"#;

    fn saved(image: &str, build: &str, tier: Option<&str>) -> Baseline {
        let mut one = Baseline::new(
            "shop@1",
            Platform::Ios,
            &format!("com.apple.CoreSimulator.SimDeviceType.iPhone-17@{image}"),
            Hardware::default(),
        );
        one.format = super::super::IMAGE_FORMAT;
        one.image = Some(super::super::Image {
            source: "00000000-0000-0000-0000-00000000A001".into(),
            build: build.into(),
            tier: tier.map(str::to_owned),
            quiet: true,
            files: 1,
            bytes: 1,
            created_at: 1_000,
            tether: "1.0.0".into(),
            list: "0".repeat(64),
        });
        assert_eq!(one.kind(), Kind::Image);
        one
    }

    #[test]
    fn rules_that_fit_nothing_installed_are_found_out() {
        let now = Installed::from_parts(Some(RUNTIMES), None);
        let could = |platform: &str, model: &str, os: &str| {
            let text = format!(r#"{{"platform":"{platform}","models":["{model}"],"os":["{os}"]}}"#);
            now.could_make(&Rules::parse(&text).unwrap())
        };
        assert_eq!(could("ios", "apple/iphone-17*", "27.*"), Some(true));
        assert_eq!(could("ios", "apple/iphone-16", "27.*"), Some(false));
        // Listed but unusable counts as gone.
        assert_eq!(could("ios", "*", "26.*"), Some(false));
        assert_eq!(could("android", "*", "*"), None);
        let unknown = Installed::default();
        let any = Rules::parse(r#"{"platform":"ios","models":["*"],"os":["*"]}"#).unwrap();
        assert_eq!(unknown.could_make(&any), None);
    }

    #[test]
    fn a_baseline_is_stale_when_its_runtime_build_tier_or_age_no_longer_fits() {
        let now = Installed::from_parts(Some(RUNTIMES), None);
        let ios = "com.apple.CoreSimulator.SimRuntime.iOS-27-0";
        let stale = |one: &Baseline| now.stale(one, None, 2_000);
        assert_eq!(stale(&saved(ios, "24A1", None)), None);
        assert_eq!(stale(&saved(ios, "24A1", Some("slim"))), None);
        assert_eq!(
            stale(&saved(ios, "24A0", None)),
            Some(Stale::RuntimeChanged)
        );
        assert_eq!(
            stale(&saved(ios, "24A1", Some("tiny"))),
            Some(Stale::TierMissing)
        );
        let old = "com.apple.CoreSimulator.SimRuntime.iOS-18-0";
        assert_eq!(
            stale(&saved(old, "22A1", Some("slim"))),
            Some(Stale::TierMissing)
        );
        // Listed but unusable counts as gone.
        let gone = "com.apple.CoreSimulator.SimRuntime.iOS-26-0";
        assert_eq!(
            stale(&saved(gone, "23A1", None)),
            Some(Stale::RuntimeMissing)
        );
        assert!(Stale::RuntimeMissing.blocks() && !Stale::RuntimeChanged.blocks());
        let one = saved(ios, "24A1", None);
        let hour = Some(Duration::from_secs(3_600));
        assert_eq!(now.stale(&one, hour, 1_000 + 3_600), None);
        assert_eq!(now.stale(&one, hour, 1_000 + 3_601), Some(Stale::TooOld));
        // A machine that cannot be asked never calls a baseline stale for its runtime.
        assert_eq!(Installed::default().stale(&one, None, 2_000), None);
    }

    #[test]
    fn a_recipe_is_stale_only_when_what_it_starts_from_is_gone() {
        let now = Installed::from_parts(Some(RUNTIMES), None);
        let recipe = |image: &str| {
            Baseline::new(
                "phone@1",
                Platform::Ios,
                &format!("com.apple.CoreSimulator.SimDeviceType.iPhone-17@{image}"),
                Hardware::default(),
            )
        };
        let age = Some(Duration::from_secs(1));
        let good = recipe("com.apple.CoreSimulator.SimRuntime.iOS-27-0");
        assert_eq!(now.stale(&good, age, u64::MAX), None);
        let gone = recipe("com.apple.CoreSimulator.SimRuntime.iOS-17-0");
        assert_eq!(now.stale(&gone, None, 0), Some(Stale::RuntimeMissing));
    }

    #[test]
    fn an_android_image_is_known_by_its_revision_and_a_kind_by_its_api_level() {
        let sdk = tempfile::tempdir().unwrap();
        let abi = if cfg!(target_arch = "aarch64") {
            "arm64-v8a"
        } else {
            "x86_64"
        };
        let image = format!("system-images/android-36/google_apis/{abi}/");
        std::fs::create_dir_all(sdk.path().join(&image)).unwrap();
        std::fs::write(
            sdk.path().join(&image).join("source.properties"),
            "Pkg.Desc=x\nPkg.Revision=7\n",
        )
        .unwrap();
        let now = Installed::from_parts(None, Some(sdk.path().to_owned()));
        let spec = now.emulator_spec("Pixel 9", "36").unwrap();
        assert_eq!(spec, format!("pixel-9@{image}"));
        assert_eq!(now.emulator_spec("Pixel 9", "35"), None);
        assert_eq!(now.emulator_spec("Pixel 9", "../36"), None);
        // An image alone starts nothing.
        assert_eq!(now.emulators(), [0; 0]);
        std::fs::create_dir(sdk.path().join("emulator")).unwrap();
        std::fs::write(sdk.path().join("emulator/emulator"), "").unwrap();
        std::fs::create_dir(sdk.path().join("system-images/android-35")).unwrap();
        assert_eq!(now.emulators(), [36]);
        assert_eq!(now.simulators(), None);
        let prepare = |api: &str| now.preparation_spec(Platform::Android, "Pixel 9", api, None);
        // A recipe can be inspected from metadata alone. An actual preparation needs the image.
        assert!(prepare("36").is_err());
        std::fs::write(sdk.path().join(&image).join("system.img"), "disk").unwrap();
        assert_eq!(prepare("36").unwrap(), spec);
        for api in ["036", "36.0", "0", "9999", "../36"] {
            assert!(prepare(api).is_err());
        }
        let recipe = Baseline::new("a@1", Platform::Android, &spec, Hardware::default());
        assert_eq!(now.build_of(&recipe).as_deref(), Some("7"));
        assert_eq!(now.preparation_build(&recipe).as_deref(), Some("7"));
        for text in [
            "Pkg.Desc=x",
            "Pkg.Revision=  ",
            "Pkg.Revision=7\nPkg.Revision=8",
        ] {
            std::fs::write(sdk.path().join(&image).join("source.properties"), text).unwrap();
            assert_eq!(
                now.emulator_spec("Pixel 9", "36").as_deref(),
                Some(spec.as_str())
            );
            assert!(prepare("36").is_err());
            assert_eq!(now.preparation_build(&recipe), None);
        }
    }

    #[test]
    fn a_device_kind_cannot_break_a_tie_between_simulator_types_in_the_newest_runtime() {
        let mut runtimes: Value = serde_json::from_str(RUNTIMES).unwrap();
        let newest = &mut runtimes["runtimes"][1]["supportedDeviceTypes"];
        newest.as_array_mut().unwrap().push(serde_json::json!({
            "name": "iPhone 17", "identifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-alt"
        }));
        let now = Installed::from_parts(Some(&runtimes.to_string()), None);
        let prepare = |os, tag| now.preparation_spec(Platform::Ios, "iPhone 17", os, tag);
        assert!(prepare("27", None).is_err_and(|error| error.contains("--from")));
        assert_eq!(
            prepare("27.0", None).ok(),
            now.simulator_spec("iPhone 17", "27.0")
        );
        assert!(prepare("27.0", Some("default")).is_err());
    }

    #[test]
    fn a_simulator_kind_takes_the_newest_installed_runtime_that_fits() {
        let now = Installed::from_parts(Some(RUNTIMES), None);
        let phone = "com.apple.CoreSimulator.SimDeviceType.iPhone-17";
        let runtime = "com.apple.CoreSimulator.SimRuntime.iOS-27";
        assert_eq!(
            now.simulator_spec("iphone 17", "27").unwrap(),
            format!("{phone}@{runtime}-10")
        );
        assert_eq!(
            now.simulator_spec("iPhone 17", "27.0").unwrap(),
            format!("{phone}@{runtime}-0")
        );
        assert_eq!(now.simulator_spec("iPhone 17", "2"), None);
        let names = || vec!["iPhone 17".to_owned()];
        assert_eq!(
            now.simulators().unwrap(),
            [("27.0".to_owned(), names()), ("27.10".to_owned(), names())]
        );
        assert_eq!(now.simulator_spec("iPhone 99", "27"), None);
    }
}
