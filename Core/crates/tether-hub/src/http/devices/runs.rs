//! Which builds of the library run on a device: the hub's refusals before it sends one, and the
//! reasons `devices explain` gives. The Mac checks what it is sent again.

use serde_json::Value;
use tether_hub_link::agent::build::{Platform, Target};
use tether_hub_link::agent::{
    ABI_REFUSED, BUILD_FOR_DEVICES, BUILD_FOR_OTHER_PLATFORM, BUILD_FOR_SIMULATORS, OS_REFUSED,
};
use tether_hub_link::device_filter::{ARM64_ONLY, X86_ONLY, older_system};
use tether_hub_link::refusal::Code;

use super::LibraryFile;

/// What the hub knows of one device that decides which builds run on it.
#[derive(Clone)]
pub(crate) struct Runs {
    pub(super) platform: Platform,
    pub(super) target: Target,
    /// The ABIs whose native code it runs, all of them. Empty when nobody said.
    abis: Vec<String>,
    /// The system version of a lab phone. A virtual device's is not compared: its Mac answers for
    /// it, as it always did.
    system: Option<String>,
}

impl Runs {
    /// For one row of the device list. None for a device no build of the library is for, such as
    /// a watchOS simulator, and for a real device that is not an enrolled lab phone.
    pub(super) fn of(summary: &Value) -> Option<Self> {
        let kind = summary["kind"].as_str()?;
        let platform = summary["platform"].as_str()?;
        if kind != "physical" {
            let has = |name| {
                (summary["capabilities"].as_array())
                    .is_some_and(|all| all.iter().any(|one| one == name))
            };
            let only = [(ARM64_ONLY, "arm64-v8a"), (X86_ONLY, "x86_64")]
                .into_iter()
                .find_map(|(name, abi)| has(name).then_some(abi));
            return Some(Self::virtual_device(
                Platform::for_device(kind, platform)?,
                only,
            ));
        }
        if !summary["lab"].is_object() {
            return None;
        }
        Some(Self {
            platform: match platform {
                "iOS" | "iPadOS" => Platform::Ios,
                "android" | "Android" => Platform::Android,
                _ => return None,
            },
            target: Target::Device,
            abis: (summary["traits"]["abi"].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            system: summary["osVersion"].as_str().map(str::to_owned),
        })
    }

    /// For a simulator or emulator, with the one ABI it runs when its host says so.
    pub(crate) fn virtual_device(platform: Platform, only: Option<&str>) -> Self {
        // An x86_64 device may run 32-bit x86 code too.
        let abis = match only {
            Some("x86_64") => vec!["x86_64".to_owned(), "x86".to_owned()],
            Some(abi) => vec![abi.to_owned()],
            None => Vec::new(),
        };
        Self {
            platform,
            target: Target::Virtual,
            abis,
            system: None,
        }
    }

    pub(super) fn is_phone(&self) -> bool {
        self.target == Target::Device
    }

    /// Whether an app can be started with variables of its own: on iOS simulators.
    pub(super) fn takes_variables(&self) -> bool {
        self.platform == Platform::Ios && !self.is_phone()
    }
}

impl LibraryFile {
    /// Why this build is not made for such a device at all. An APK serves emulators and phones.
    pub(super) fn wrong_target(&self, runs: &Runs) -> Option<&'static str> {
        if self.platform != runs.platform {
            return Some(if runs.is_phone() {
                BUILD_FOR_OTHER_PLATFORM
            } else {
                "Choose a build matching this virtual device."
            });
        }
        if self.platform == Platform::Android || self.for_devices == runs.is_phone() {
            return None;
        }
        Some(if self.for_devices {
            BUILD_FOR_DEVICES
        } else {
            BUILD_FOR_SIMULATORS
        })
    }

    /// Why a device of the right kind cannot run this build, when the hub knows, with the code
    /// for it.
    fn unfit(&self, runs: &Runs) -> Option<(Code, String)> {
        let abis = self.abis.as_deref().filter(|list| !list.is_empty());
        if let Some(abis) = abis
            && !runs.abis.is_empty()
            && !abis
                .split(',')
                .any(|abi| runs.abis.iter().any(|runs| runs == abi))
        {
            // The first is the device's own; it only translates the others, or runs them as an
            // older kind of the same.
            let needs = if runs.is_phone() {
                runs.abis.join(" or ")
            } else {
                runs.abis[0].clone()
            };
            let reason = format!("{ABI_REFUSED}{abis} only, and this device needs {needs}.");
            return Some((Code::WrongAbi, reason));
        }
        let (has, needs) = (runs.system.as_deref()?, self.minimum_os.as_deref()?);
        (self.platform == Platform::Ios && older_system(has, needs)?).then(|| {
            let reason = format!("{OS_REFUSED}{needs} or later, and this device has {has}.");
            (Code::OsTooOld, reason)
        })
    }

    pub(crate) fn refusal(&self, runs: &Runs) -> Option<String> {
        self.unfit(runs).map(|(_, reason)| reason)
    }

    /// The code for what keeps this build off a device, for `devices explain`.
    pub(super) fn mismatch(&self, runs: Option<&Runs>) -> Option<Code> {
        let Some(runs) = runs.filter(|runs| self.wrong_target(runs).is_none()) else {
            return Some(Code::WrongTarget);
        };
        self.unfit(runs).map(|(code, _)| code)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn build(platform: Platform, for_devices: bool) -> LibraryFile {
        LibraryFile {
            name: "file".into(),
            bytes: 1,
            bundle: None,
            digest: None,
            abis: None,
            platform,
            for_devices,
            minimum_os: None,
        }
    }

    fn phone(platform: &str) -> Runs {
        Runs::of(&json!({
            "kind": "physical", "platform": platform, "osVersion": "18.2", "lab": {"state": "ready"},
            "traits": {"abi": ["arm64-v8a", "armeabi-v7a"]},
        }))
        .unwrap()
    }

    #[test]
    fn library_builds_require_a_matching_mobile_platform_and_kind() {
        let platform = |kind: &str, os: &str| {
            Runs::of(&json!({"kind":kind, "platform":os})).map(|runs| runs.platform)
        };
        for os in ["iOS", "iPadOS"] {
            assert!(matches!(platform("simulator", os), Some(Platform::Ios)));
            assert!(platform("emulator", os).is_none());
        }
        for os in ["android", "Android"] {
            assert!(matches!(platform("emulator", os), Some(Platform::Android)));
            assert!(platform("simulator", os).is_none());
        }
        for os in ["watchOS", "tvOS", "visionOS", "other", ""] {
            assert!(platform("simulator", os).is_none());
        }
        // A real device is one only while its Mac lists it as a lab phone.
        for os in ["iOS", "android"] {
            assert!(platform("physical", os).is_none());
            assert!(phone(os).is_phone());
        }
        assert!(Runs::of(&json!({"kind":"physical", "platform":"watchOS", "lab":{}})).is_none());
        assert!(Runs::of(&json!({"kind":"simulator"})).is_none());
    }

    #[test]
    fn a_build_goes_only_to_the_kind_of_device_it_was_made_for() {
        let simulator = Runs::virtual_device(Platform::Ios, None);
        let emulator = Runs::virtual_device(Platform::Android, None);
        let (iphone, android) = (phone("iOS"), phone("Android"));
        let for_simulators = build(Platform::Ios, false);
        let for_devices = build(Platform::Ios, true);
        let apk = build(Platform::Android, false);

        assert_eq!(for_simulators.wrong_target(&simulator), None);
        assert_eq!(for_devices.wrong_target(&iphone), None);
        assert_eq!(apk.wrong_target(&emulator), None);
        assert_eq!(apk.wrong_target(&android), None);

        assert_eq!(
            for_simulators.wrong_target(&iphone),
            Some(BUILD_FOR_SIMULATORS)
        );
        assert_eq!(
            for_devices.wrong_target(&simulator),
            Some(BUILD_FOR_DEVICES)
        );
        assert_eq!(apk.wrong_target(&iphone), Some(BUILD_FOR_OTHER_PLATFORM));
        assert_eq!(
            for_devices.wrong_target(&android),
            Some(BUILD_FOR_OTHER_PLATFORM)
        );
        for (file, runs) in [
            (&for_simulators, Some(&iphone)),
            (&for_devices, Some(&simulator)),
            (&apk, Some(&iphone)),
            (&for_devices, Some(&android)),
            (&for_devices, Some(&emulator)),
            (&apk, None),
        ] {
            assert_eq!(file.mismatch(runs), Some(Code::WrongTarget));
        }
        assert!(!iphone.takes_variables() && simulator.takes_variables());
    }

    #[test]
    fn refuses_native_code_only_where_the_device_is_known_not_to_run_it() {
        let refusal = |abis: Option<&str>, runs: &Runs| {
            let file = LibraryFile {
                abis: abis.map(str::to_owned),
                ..build(Platform::Android, false)
            };
            file.refusal(runs)
        };
        let arm = Runs::virtual_device(Platform::Android, Some("arm64-v8a"));
        assert_eq!(
            refusal(Some("armeabi-v7a,x86_64"), &arm).as_deref(),
            Some(
                "This APK has native code for armeabi-v7a,x86_64 only, and this device needs arm64-v8a."
            )
        );
        for runs in [None, Some(""), Some("arm64-v8a"), Some("arm64-v8a,x86_64")] {
            assert_eq!(refusal(runs, &arm), None, "{runs:?}");
        }
        let unknown = Runs::virtual_device(Platform::Android, None);
        assert_eq!(refusal(Some("x86_64"), &unknown), None);
        // An emulator of an x86_64 image.
        let intel = Runs::virtual_device(Platform::Android, Some("x86_64"));
        assert_eq!(
            refusal(Some("arm64-v8a"), &intel).as_deref(),
            Some("This APK has native code for arm64-v8a only, and this device needs x86_64.")
        );
        for runs in [None, Some(""), Some("x86"), Some("arm64-v8a,x86_64")] {
            assert_eq!(refusal(runs, &intel), None, "{runs:?}");
        }
        // A phone runs every ABI its Mac measured.
        let phone = phone("android");
        assert_eq!(refusal(Some("armeabi-v7a"), &phone), None);
        let reason = refusal(Some("x86_64"), &phone).unwrap();
        assert_eq!(
            reason,
            "This APK has native code for x86_64 only, and this device needs arm64-v8a or armeabi-v7a."
        );
        assert_eq!(Code::of_sentence(&reason), Some(Code::WrongAbi));
    }

    #[test]
    fn a_phone_with_an_older_system_than_the_app_needs_is_refused() {
        let file = |needs: Option<&str>| LibraryFile {
            minimum_os: needs.map(str::to_owned),
            ..build(Platform::Ios, true)
        };
        let phone = phone("iOS");
        let reason = file(Some("18.4")).refusal(&phone).unwrap();
        assert_eq!(
            reason,
            "This build needs iOS 18.4 or later, and this device has 18.2."
        );
        assert_eq!(Code::of_sentence(&reason), Some(Code::OsTooOld));
        assert_eq!(
            file(Some("26.0")).mismatch(Some(&phone)),
            Some(Code::OsTooOld)
        );
        for needs in [None, Some("18.2"), Some("18"), Some("17.6.1"), Some("odd")] {
            assert_eq!(file(needs).refusal(&phone), None, "{needs:?}");
        }
        // The Mac answers for its simulators.
        let simulator = Runs::virtual_device(Platform::Ios, None);
        let old = LibraryFile {
            for_devices: false,
            ..file(Some("99.0"))
        };
        assert_eq!(old.mismatch(Some(&simulator)), None);
    }
}
