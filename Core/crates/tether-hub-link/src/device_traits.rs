//! What a host measured of one device, as opposed to what an operator says of it.
//!
//! A host fills in only what it read from the device, its image or its own hardware, and leaves
//! out the rest: a missing trait means "not measured", never "no". [`model_key`] gives a model one
//! name on every host, whether the device is a simulator, an emulator or a real phone.

use serde::{Deserialize, Serialize};

/// The feature a host lists in its hello when it reports [`DeviceTraits`]. A hub drops traits from
/// a host that does not list it.
pub const FEATURE_DEVICE_TRAITS: &str = "device_traits_v1";

pub const GPU_HARDWARE: &str = "hardware";
pub const GPU_SOFTWARE: &str = "software";
/// The guest is deleted after one lease. It says only what happens to the device.
pub const RETENTION_DISCARDED: &str = "discarded";
/// The device outlives a lease.
pub const RETENTION_KEPT: &str = "kept";
pub const FORMS: &[&str] = &["phone", "tablet", "foldable", "watch", "tv", "headset"];

const MAX_ABIS: usize = 8;
const MAX_KEY_PART: usize = 64;

/// The measured traits of one device. Every field is optional, and an unmeasured one is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceTraits {
    /// The processor architectures the device runs code for, its own first: `arm64-v8a` on
    /// Android, `arm64` on a simulator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub abi: Vec<String>,
    /// [`GPU_HARDWARE`] or [`GPU_SOFTWARE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    /// One of [`FORMS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<String>,
    /// The normalised model ([`model_key`]), such as `apple/iphone-17-pro`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_key: Option<String>,
    /// [`RETENTION_DISCARDED`] or [`RETENTION_KEPT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<String>,
}

impl DeviceTraits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Drops every value outside the vocabulary. A value is never shortened into another one.
    pub fn bounded(mut self) -> Self {
        self.abi.retain(|name| valid_abi(name));
        self.abi.truncate(MAX_ABIS);
        self.gpu = self
            .gpu
            .filter(|gpu| matches!(gpu.as_str(), GPU_HARDWARE | GPU_SOFTWARE));
        self.form = self.form.filter(|form| FORMS.contains(&form.as_str()));
        self.model_key = self.model_key.filter(|key| valid_model_key(key));
        self.retention = self.retention.filter(|value| valid_retention(value));
        self
    }

    /// Whether the device needs `arm64-v8a` code: that is its own architecture and it runs no
    /// Intel code. Older images also list 32-bit ARM, which the processor of a Mac with Apple
    /// silicon does not run. The `abi_arm64` capability comes from here, so the two agree.
    pub fn arm64_only(&self) -> bool {
        self.abi.first().is_some_and(|own| own == "arm64-v8a")
            && !self.abi.iter().any(|name| name.starts_with("x86"))
    }

    /// Whether the device needs Intel code: `x86_64` is its own architecture and its image
    /// translates no ARM code. The `abi_x86_64` capability comes from here.
    pub fn intel_only(&self) -> bool {
        self.abi.first().is_some_and(|own| own == "x86_64")
            && !self.abi.iter().any(|name| name.starts_with("arm"))
    }

    /// The capability that names the only architecture an Android device runs, if it runs one.
    pub fn abi_capability(&self) -> Option<&'static str> {
        if self.arm64_only() {
            Some(crate::device_filter::ARM64_ONLY)
        } else {
            self.intel_only().then_some(crate::device_filter::X86_ONLY)
        }
    }

    /// Whether two reports can be of one device. A trait that one of them does not hold says
    /// nothing, because some traits can be measured only while the device runs. For the same
    /// reason only the first architecture counts: the image names one, the running guest all.
    pub fn compatible(&self, other: &Self) -> bool {
        fn agree<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
            match (one, other) {
                (Some(one), Some(other)) => one == other,
                _ => true,
            }
        }
        agree(self.abi.first(), other.abi.first())
            && agree(self.gpu.as_ref(), other.gpu.as_ref())
            && agree(self.form.as_ref(), other.form.as_ref())
            && agree(self.model_key.as_ref(), other.model_key.as_ref())
            && agree(self.retention.as_ref(), other.retention.as_ref())
    }
}

fn valid_abi(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

pub fn valid_retention(value: &str) -> bool {
    matches!(value, RETENTION_DISCARDED | RETENTION_KEPT)
}

/// Whether `key` has the shape [`model_key`] gives: `maker/model`, both of lowercase letters,
/// digits and single dashes.
pub fn valid_model_key(key: &str) -> bool {
    let part = |text: &str| {
        text.len() <= MAX_KEY_PART
            && text.split('-').all(|word| {
                !word.is_empty()
                    && word
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            })
    };
    key.split_once('/')
        .is_some_and(|(maker, model)| part(maker) && part(model))
}

/// What a host knows of a device's model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource<'a> {
    /// A simulator's device type, `com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro`.
    SimulatorType(&'a str),
    /// The name Apple sells a device under, `iPhone 17 Pro`. A real iPhone's product type
    /// (`iPhone18,1`) is not a name: the host's name table turns it into one first.
    AppleName(&'a str),
    /// An Android device's maker and model, or an emulator's hardware profile (`pixel_9`), whose
    /// maker is often missing. `form` names a device that is no particular model.
    Android {
        maker: Option<&'a str>,
        model: &'a str,
        form: Option<&'a str>,
    },
    /// A real Android phone known only by one label, its maker first: `samsung SM-S921B`.
    AndroidLabel(&'a str),
}

/// The one name of a model on every host, or None when the source names no model.
pub fn model_key(source: ModelSource<'_>) -> Option<String> {
    let key = match source {
        ModelSource::SimulatorType(id) => {
            apple(id.strip_prefix("com.apple.CoreSimulator.SimDeviceType.")?)?
        }
        ModelSource::AppleName(name) => apple(name)?,
        ModelSource::Android { maker, model, form } => android(maker, model, form)?,
        ModelSource::AndroidLabel(label) => {
            let (maker, model) = label.trim().split_once(char::is_whitespace)?;
            android(Some(maker), model, None)?
        }
    };
    valid_model_key(&key).then_some(key)
}

/// Lowercase words joined by single dashes. A plus is part of a name ("8+" is not "8").
pub fn slug(text: &str) -> String {
    let mut words = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            // Apple writes "iPhone Xʀ" and "iPhone Xs" in its device types' names.
            'ʀ' => words.push('r'),
            '+' => words.push_str(" plus "),
            c if c.is_ascii_alphanumeric() => words.push(c.to_ascii_lowercase()),
            _ => words.push(' '),
        }
    }
    words.split_whitespace().collect::<Vec<_>>().join("-")
}

/// Identifiers and names differ in what they leave out: an identifier may hold the memory size
/// or the picture size, a name says "(1st generation)" where the identifier says nothing.
fn apple(text: &str) -> Option<String> {
    // "iPhone18,1" is a product type.
    if text.contains(',') {
        return None;
    }
    let mut name = slug(text);
    if let Some(at) = name.find("-at-") {
        name.truncate(at);
    }
    if let Some((rest, last)) = name.rsplit_once('-')
        && let Some(size) = last.strip_suffix("gb")
        && !size.is_empty()
        && size.bytes().all(|c| c.is_ascii_digit())
    {
        name = rest.to_owned();
    }
    for ending in ["-1st-generation", "-1080p"] {
        if let Some(rest) = name.strip_suffix(ending) {
            name = rest.to_owned();
        }
    }
    // "Apple-TV-4K-3rd-generation-4K": the last 4K is the picture size, the first the model.
    if let Some(rest) = name.strip_suffix("-4k")
        && (rest.starts_with("apple-tv-4k") || rest == "apple-vision-pro")
    {
        name = rest.to_owned();
    }
    // The first iPad Pro's identifier does not say its size.
    if name == "ipad-pro" {
        name.push_str("-12-9-inch");
    }
    // A family alone is no model.
    let family = [
        "iphone-",
        "ipad-",
        "ipod-touch-",
        "apple-watch-",
        "apple-vision-",
    ]
    .iter()
    .any(|family| name.starts_with(family));
    (family || name == "apple-tv" || name.starts_with("apple-tv-")).then(|| format!("apple/{name}"))
}

fn android(maker: Option<&str>, model: &str, form: Option<&str>) -> Option<String> {
    let maker = maker
        .map(slug)
        .filter(|maker| !matches!(maker.as_str(), "" | "unknown"));
    let model = slug(model);
    let google_model = ["pixel", "nexus"].iter().any(|line| {
        model
            .strip_prefix(line)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    });
    // An emulator's guest calls itself "sdk_gphone64_arm64" by Google, and the plain hardware
    // profiles ("medium_phone") are by "Generic".
    match maker.as_deref() {
        None | Some("google" | "generic") if google_model => Some(format!("google/{model}")),
        None | Some("google" | "generic") => form
            .filter(|form| FORMS.contains(form))
            .map(|form| format!("generic/android-{form}")),
        Some(maker) => {
            // Some makers repeat their name in the model.
            let own = model
                .strip_prefix(maker)
                .and_then(|rest| rest.strip_prefix('-'))
                .unwrap_or(&model);
            (!own.is_empty()).then(|| format!("{maker}/{own}"))
        }
    }
}

/// Whether a guest draws on a real graphics processor, from the renderer it reports: the text
/// after `GLES:` in `dumpsys SurfaceFlinger`. None when the text does not say.
pub fn gpu_of_renderer(renderer: &str) -> Option<&'static str> {
    let text = renderer.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    if [
        "swiftshader",
        "llvmpipe",
        "lavapipe",
        "softpipe",
        "software",
    ]
    .iter()
    .any(|name| text.contains(name))
    {
        return Some(GPU_SOFTWARE);
    }
    // The emulator's translator names the processor beneath it in brackets. Without them the
    // text does not say what draws.
    if let Some((_, beneath)) = text.split_once("opengl es translator")
        && !beneath.trim_start().starts_with('(')
    {
        return None;
    }
    Some(GPU_HARDWARE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_has_one_key_from_every_source() {
        // Each row: a simulator's device type, the name of the same model, the key.
        for (id, name, key) in [
            ("iPhone-17-Pro", "iPhone 17 Pro", "apple/iphone-17-pro"),
            ("iPhone-Air", "iPhone Air", "apple/iphone-air"),
            ("iPhone-Duo", "iPhone Duo", "apple/iphone-duo"),
            ("iPhone-8-Plus", "iPhone 8 Plus", "apple/iphone-8-plus"),
            ("iPhone-XR", "iPhone Xʀ", "apple/iphone-xr"),
            ("iPhone-SE", "iPhone SE (1st generation)", "apple/iphone-se"),
            (
                "iPhone-SE-3rd-generation",
                "iPhone SE (3rd generation)",
                "apple/iphone-se-3rd-generation",
            ),
            (
                "iPad-Pro",
                "iPad Pro (12.9-inch) (1st generation)",
                "apple/ipad-pro-12-9-inch",
            ),
            (
                "iPad-Pro--12-9-inch---2nd-generation-",
                "iPad Pro (12.9-inch) (2nd generation)",
                "apple/ipad-pro-12-9-inch-2nd-generation",
            ),
            (
                "iPad-Pro-13-inch-M5-12GB",
                "iPad Pro 13-inch (M5)",
                "apple/ipad-pro-13-inch-m5",
            ),
            (
                "iPad-Air--4th-generation-",
                "iPad Air (4th generation)",
                "apple/ipad-air-4th-generation",
            ),
            (
                "Apple-Watch-Series-11-46mm",
                "Apple Watch Series 11 (46mm)",
                "apple/apple-watch-series-11-46mm",
            ),
            (
                "Apple-TV-4K-3rd-generation-4K",
                "Apple TV 4K (3rd generation)",
                "apple/apple-tv-4k-3rd-generation",
            ),
            (
                "Apple-TV-4K-3rd-generation-1080p",
                "Apple TV 4K (3rd generation) (at 1080p)",
                "apple/apple-tv-4k-3rd-generation",
            ),
            ("Apple-TV-1080p", "Apple TV", "apple/apple-tv"),
            (
                "Apple-Vision-Pro-4K",
                "Apple Vision Pro",
                "apple/apple-vision-pro",
            ),
        ] {
            let id = format!("com.apple.CoreSimulator.SimDeviceType.{id}");
            assert_eq!(
                model_key(ModelSource::SimulatorType(&id)).as_deref(),
                Some(key),
                "{id}"
            );
            assert_eq!(
                model_key(ModelSource::AppleName(name)).as_deref(),
                Some(key),
                "{name}"
            );
        }
    }

    #[test]
    fn a_source_that_names_no_model_gives_no_key() {
        for name in ["iPhone18,1", "iPhone", "iPad", "", "Test phone", "iPhone+,"] {
            assert_eq!(model_key(ModelSource::AppleName(name)), None, "{name}");
        }
        for id in [
            "iPhone-17-Pro",
            "com.example.SimDeviceType.iPhone-17-Pro",
            "com.apple.CoreSimulator.SimDeviceType.",
        ] {
            assert_eq!(model_key(ModelSource::SimulatorType(id)), None, "{id}");
        }
        for label in ["", "samsung", "unknown sdk_gphone64_arm64"] {
            assert_eq!(model_key(ModelSource::AndroidLabel(label)), None, "{label}");
        }
        let long = "x".repeat(65);
        assert_eq!(
            model_key(ModelSource::Android {
                maker: Some("Example"),
                model: &long,
                form: None
            }),
            None
        );
    }

    #[test]
    fn android_makers_models_and_profiles_share_keys() {
        let phone = Some("phone");
        for (maker, model, form, key) in [
            (Some("Google"), "Pixel 9", phone, Some("google/pixel-9")),
            (Some("Google"), "pixel_9", None, Some("google/pixel-9")),
            (None, "pixel_9", phone, Some("google/pixel-9")),
            (
                None,
                "pixel_9_pro_fold",
                None,
                Some("google/pixel-9-pro-fold"),
            ),
            (None, "Nexus 5X", phone, Some("google/nexus-5x")),
            (Some("samsung"), "SM-S921B", None, Some("samsung/sm-s921b")),
            (Some("HTC"), "HTC One", None, Some("htc/one")),
            (Some("Example"), "S24+", None, Some("example/s24-plus")),
            (
                Some("Google"),
                "sdk_gphone64_arm64",
                phone,
                Some("generic/android-phone"),
            ),
            (
                Some("Generic"),
                "medium_phone",
                phone,
                Some("generic/android-phone"),
            ),
            (
                None,
                "7.6in_foldable",
                Some("foldable"),
                Some("generic/android-foldable"),
            ),
            (None, "pixelated", phone, Some("generic/android-phone")),
            // Neither a model nor a form.
            (None, "medium_phone", None, None),
            (None, "medium_phone", Some("toaster"), None),
        ] {
            assert_eq!(
                model_key(ModelSource::Android { maker, model, form }).as_deref(),
                key,
                "{maker:?} {model}"
            );
        }
        assert_eq!(
            model_key(ModelSource::AndroidLabel("Google Pixel 9")).as_deref(),
            Some("google/pixel-9")
        );
        assert_eq!(
            model_key(ModelSource::AndroidLabel("samsung SM-S921B")).as_deref(),
            Some("samsung/sm-s921b")
        );
    }

    #[test]
    fn only_a_renderer_that_names_what_draws_counts() {
        for (renderer, gpu) in [
            (
                "Google (Apple), Android Emulator OpenGL ES Translator (Apple M4), OpenGL ES 3.0",
                Some(GPU_HARDWARE),
            ),
            (
                "Google (Google Inc. (Google)), Android Emulator OpenGL ES Translator (ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero)))), OpenGL ES 3.0",
                Some(GPU_SOFTWARE),
            ),
            (
                "Mesa, llvmpipe (LLVM 17.0.6, 128 bits), OpenGL ES 3.2",
                Some(GPU_SOFTWARE),
            ),
            (
                "Qualcomm, Adreno (TM) 750, OpenGL ES 3.2",
                Some(GPU_HARDWARE),
            ),
            (
                "Google, Android Emulator OpenGL ES Translator, OpenGL ES 3.0",
                None,
            ),
            ("  ", None),
        ] {
            assert_eq!(gpu_of_renderer(renderer), gpu, "{renderer}");
        }
    }

    #[test]
    fn unknown_values_are_dropped_and_never_shortened() {
        let traits: DeviceTraits = serde_json::from_value(serde_json::json!({
            "abi": ["arm64-v8a", "", "two words", "x".repeat(33)],
            "gpu": "metal", "form": "toaster", "model_key": "Apple/iPhone", "retention": "maybe",
            "later": true,
        }))
        .unwrap();
        let traits = traits.bounded();
        assert_eq!(
            traits,
            DeviceTraits {
                abi: vec!["arm64-v8a".into()],
                ..Default::default()
            }
        );
        assert!(traits.arm64_only());
        assert!(DeviceTraits::default().bounded().is_empty());
        for bad in [
            "apple",
            "/iphone",
            "apple/",
            "apple/a/b",
            "apple/a--b",
            "apple/-a",
        ] {
            assert!(!valid_model_key(bad), "{bad}");
        }
    }

    #[test]
    fn a_trait_measured_later_does_not_make_another_device() {
        let off = DeviceTraits {
            abi: vec!["arm64-v8a".into()],
            form: Some("phone".into()),
            ..Default::default()
        };
        let mut on = off.clone();
        on.gpu = Some(GPU_HARDWARE.into());
        on.abi.push("armeabi-v7a".into());
        assert!(off.compatible(&on) && on.compatible(&off));
        assert!(off.compatible(&DeviceTraits::default()));
        let mut other = on.clone();
        assert!(on.arm64_only(), "32-bit ARM in the list changes nothing");
        other.gpu = Some(GPU_SOFTWARE.into());
        assert!(!on.compatible(&other));
        other = on.clone();
        other.abi = vec!["x86_64".into()];
        assert!(!off.compatible(&other));
    }
}
