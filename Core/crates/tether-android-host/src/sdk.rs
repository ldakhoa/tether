//! The Android SDK the host uses: where it is, the emulator and adb in it, their versions and
//! the system images installed. The host never installs or downloads anything into it.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::HostError;

/// The SDK folder and what the host needs from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdk {
    pub root: PathBuf,
}

/// One installed system image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemImage {
    /// The API level: the leading number of the platform folder.
    pub api: u32,
    /// The platform folder as the SDK names it: `android-35`, `android-36.1`,
    /// `android-35-ext19`.
    pub platform: String,
    /// `default`, `google_apis`, `google_apis_playstore` and the like.
    pub tag: String,
    /// `arm64-v8a` or `x86_64`.
    pub abi: String,
    /// The folder holding `system.img`.
    pub folder: PathBuf,
    pub tag_display: Option<String>,
}

impl SystemImage {
    /// The SDK package path: `system-images;android-35;google_apis;arm64-v8a`.
    pub fn package(&self) -> String {
        format!("system-images;{};{};{}", self.platform, self.tag, self.abi)
    }

    /// The folder relative to the SDK, as an AVD's `image.sysdir.1` names it, and the id by which
    /// a saved device names its image.
    pub fn relative_folder(&self) -> String {
        format!("system-images/{}/{}/{}/", self.platform, self.tag, self.abi)
    }

    /// The Android version of the image, as the Mac app names it for the same API level.
    pub fn version(&self) -> String {
        android_version(self.api)
    }

    /// The ABIs whose apps run on this image, which may translate some: Google's images for
    /// x86_64 usually run arm64 apps too. The image's own ABI alone when it does not say.
    pub fn app_abis(&self) -> Vec<String> {
        let own = vec![self.abi.clone()];
        let Ok(text) = fs::read_to_string(self.folder.join("build.prop")) else {
            return own;
        };
        text.lines()
            .find_map(|line| {
                line.strip_prefix("ro.system.product.cpu.abilist=")
                    .or_else(|| line.strip_prefix("ro.product.cpu.abilist="))
            })
            .map(|list| {
                list.split(',')
                    .map(|abi| abi.trim().to_owned())
                    .filter(|abi| !abi.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|list| !list.is_empty())
            .unwrap_or(own)
    }
}

fn android_version(api: u32) -> String {
    match api {
        21 => "5.0",
        22 => "5.1",
        23 => "6.0",
        24 => "7.0",
        25 => "7.1",
        26 => "8.0",
        27 => "8.1",
        28 => "9",
        29 => "10",
        30 => "11",
        31 => "12",
        32 => "12L",
        33 => "13",
        34 => "14",
        35 => "15",
        36 => "16",
        37 => "17",
        _ => return format!("API {api}"),
    }
    .to_owned()
}

/// The ABI of system images this machine runs without translation.
pub fn host_abi() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("arm64-v8a"),
        "x86_64" => Some("x86_64"),
        _ => None,
    }
}

pub(crate) fn is_executable(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

fn absolute_variable(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

impl Sdk {
    /// The folder given, else `ANDROID_HOME`, `ANDROID_SDK_ROOT`, then the standard place for
    /// this system (`~/Library/Android/sdk` on macOS, `~/Android/Sdk` on Linux): the first that
    /// holds an emulator.
    pub fn locate(given: Option<&Path>) -> Result<Self, HostError> {
        if let Some(root) = given {
            if !root.is_absolute() {
                return Err(HostError::Setup(
                    "The Android SDK folder must be an absolute path.".into(),
                ));
            }
            if !root.is_dir() {
                return Err(HostError::Setup(format!(
                    "The Android SDK folder {} does not exist.",
                    root.display()
                )));
            }
            return Ok(Self {
                root: root.to_owned(),
            });
        }
        Self::usual_root()
            .filter(|root| root.is_dir())
            .map(|root| Self { root })
            .ok_or_else(|| {
                HostError::Setup("No Android SDK found. Set ANDROID_HOME to the SDK folder.".into())
            })
    }

    /// Where the SDK is without a folder given: the first of `ANDROID_HOME`, `ANDROID_SDK_ROOT`
    /// and the standard place that holds an emulator, else the first that exists, else the first
    /// of them, for a message that names it.
    pub fn usual_root() -> Option<PathBuf> {
        let standard = if cfg!(target_os = "macos") {
            "Library/Android/sdk"
        } else {
            "Android/Sdk"
        };
        let candidates: Vec<PathBuf> = [
            absolute_variable("ANDROID_HOME"),
            absolute_variable("ANDROID_SDK_ROOT"),
            absolute_variable("HOME").map(|home| home.join(standard)),
        ]
        .into_iter()
        .flatten()
        .collect();
        candidates
            .iter()
            .find(|root| is_executable(&root.join("emulator/emulator")))
            .or_else(|| candidates.iter().find(|root| root.is_dir()))
            .or(candidates.first())
            .cloned()
    }

    /// The emulator program, with links in its path resolved: it replaces itself with the QEMU
    /// beside its real place, and a marker proves that process by its path.
    pub fn emulator(&self) -> PathBuf {
        let program = self.root.join("emulator/emulator");
        fs::canonicalize(&program).unwrap_or(program)
    }

    /// The folder the emulator and the QEMU it becomes live in: a marker proves a process by it.
    pub fn emulator_folder(&self) -> PathBuf {
        let program = self.emulator();
        program.parent().map(Path::to_owned).unwrap_or(program)
    }

    pub fn adb(&self) -> PathBuf {
        self.root.join("platform-tools/adb")
    }

    /// `Pkg.Revision` of an SDK package folder, such as `emulator` or `platform-tools`.
    pub fn revision(&self, package: &str) -> Option<String> {
        let text = fs::read_to_string(self.root.join(package).join("source.properties")).ok()?;
        crate::parse::properties(&text).remove("Pkg.Revision")
    }

    /// The system images installed for `abi`, newest API first.
    pub fn images(&self, abi: &str) -> Vec<SystemImage> {
        let mut images = Vec::new();
        let folder = self.root.join("system-images");
        for api_folder in children(&folder) {
            let Some(platform) = api_folder.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some(api) = api_level(platform) else {
                continue;
            };
            for tag_folder in children(&api_folder) {
                let image = tag_folder.join(abi);
                if !image.join("system.img").is_file() {
                    continue;
                }
                let Some(tag) = tag_folder.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let properties = fs::read_to_string(image.join("source.properties"))
                    .map(|text| crate::parse::properties(&text))
                    .unwrap_or_default();
                images.push(SystemImage {
                    api,
                    platform: platform.to_owned(),
                    tag: tag.to_owned(),
                    abi: abi.to_owned(),
                    folder: image,
                    tag_display: properties.get("SystemImage.TagDisplay").cloned(),
                });
            }
        }
        images.sort_by(|a, b| {
            b.api
                .cmp(&a.api)
                .then_with(|| b.platform.cmp(&a.platform))
                .then_with(|| a.tag.cmp(&b.tag))
        });
        images
    }

    /// The image a request names: `android-35`, `35`, or a full package path. Without one, the
    /// newest image installed. Prefers images without the Play Store, which cannot be rooted
    /// for `uiautomator` and ask for a Google account.
    pub fn image(&self, request: Option<&str>, abi: &str) -> Result<SystemImage, HostError> {
        let images = self.images(abi);
        let rank = |image: &SystemImage| match image.tag.as_str() {
            "google_apis" => 0,
            "default" => 1,
            "google_apis_playstore" => 3,
            _ => 2,
        };
        let chosen = match request {
            None => images
                .iter()
                .min_by_key(|image| (u32::MAX - image.api, rank(image))),
            Some(request) if request.starts_with("system-images;") => {
                images.iter().find(|image| image.package() == request)
            }
            Some(request) => {
                let platform = if request.starts_with("android-") {
                    request.to_owned()
                } else {
                    format!("android-{request}")
                };
                // An exact platform folder first (`android-36.1`), then any image of the API
                // level (`35` also finds `android-35-ext19`).
                images
                    .iter()
                    .filter(|image| image.platform == platform)
                    .min_by_key(|image| rank(image))
                    .or_else(|| {
                        let api = api_level(&platform)?;
                        images
                            .iter()
                            .filter(|image| image.api == api)
                            .min_by_key(|image| (rank(image), image.platform != platform))
                    })
            }
        };
        chosen.cloned().ok_or_else(|| {
            let installed: Vec<String> = images.iter().map(SystemImage::package).collect();
            let wanted = request.unwrap_or("any");
            if installed.is_empty() {
                HostError::Setup(format!(
                    "No {abi} system image is installed. Install one with `sdkmanager \"system-images;android-35;google_apis;{abi}\"`."
                ))
            } else {
                HostError::Setup(format!(
                    "No installed {abi} system image matches {wanted}. Installed: {}.",
                    installed.join(", ")
                ))
            }
        })
    }
}

/// The API level of a platform folder: `android-35` → 35, `android-36.1` → 36,
/// `android-35-ext19` → 35. Code names (`android-Baklava`) have none.
pub(crate) fn api_level(platform: &str) -> Option<u32> {
    let rest = platform.strip_prefix("android-")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[digits.len()..];
    if !(after.is_empty() || after.starts_with('.') || after.starts_with('-')) {
        return None;
    }
    digits.parse().ok()
}

fn children(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An SDK folder with two images and the package files the host reads.
    pub fn fake_sdk(root: &Path) -> Sdk {
        // For both kinds of processor, so that the tests of a start run on either.
        for (api, tag) in [
            (34, "google_apis"),
            (35, "google_apis_playstore"),
            (35, "google_apis"),
        ] {
            for abi in ["arm64-v8a", "x86_64"] {
                let folder = root.join(format!("system-images/android-{api}/{tag}/{abi}"));
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("system.img"), b"").unwrap();
                fs::write(
                    folder.join("source.properties"),
                    format!("SystemImage.TagDisplay=Tag {tag}\n"),
                )
                .unwrap();
            }
        }
        for (package, revision) in [("emulator", "37.3.10"), ("platform-tools", "37.0.3")] {
            fs::create_dir_all(root.join(package)).unwrap();
            fs::write(
                root.join(package).join("source.properties"),
                format!("Pkg.Desc=x\nPkg.Revision={revision}\n"),
            )
            .unwrap();
        }
        for program in ["emulator/emulator", "platform-tools/adb"] {
            let path = root.join(program);
            if !path.exists() {
                fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
                fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                    .unwrap();
            }
        }
        Sdk {
            root: root.to_owned(),
        }
    }

    #[test]
    fn the_emulator_is_named_by_its_real_place() {
        let folder = tempfile::tempdir().unwrap();
        let real = fake_sdk(&folder.path().join("real"));
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&real.root, &link).unwrap();
        let sdk = Sdk::locate(Some(&link)).unwrap();
        // QEMU runs from the resolved path; a marker written with the link would not prove it.
        assert_eq!(
            sdk.emulator(),
            fs::canonicalize(real.root.join("emulator/emulator")).unwrap()
        );
        assert_eq!(
            sdk.emulator_folder(),
            fs::canonicalize(real.root.join("emulator")).unwrap()
        );
    }

    #[test]
    fn finds_images_and_versions() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = fake_sdk(folder.path());
        assert_eq!(sdk.revision("emulator").as_deref(), Some("37.3.10"));
        let images = sdk.images("arm64-v8a");
        assert_eq!(images.len(), 3);
        assert_eq!(images[0].api, 35);
        assert_eq!(sdk.images("x86_64").len(), 3);
        assert!(sdk.images("riscv64").is_empty());
    }

    #[test]
    fn reads_image_folders_with_a_minor_version_or_an_extension() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = fake_sdk(folder.path());
        for platform in ["android-36.1", "android-35-ext19", "android-Baklava"] {
            let image = folder
                .path()
                .join(format!("system-images/{platform}/google_apis/arm64-v8a"));
            fs::create_dir_all(&image).unwrap();
            fs::write(image.join("system.img"), b"").unwrap();
        }
        let platforms: Vec<String> = sdk
            .images("arm64-v8a")
            .into_iter()
            .map(|image| image.platform)
            .collect();
        assert_eq!(
            platforms,
            [
                "android-36.1",
                "android-35-ext19",
                "android-35",
                "android-35",
                "android-34"
            ]
        );
        let newest = sdk.image(None, "arm64-v8a").unwrap();
        assert_eq!(
            newest.package(),
            "system-images;android-36.1;google_apis;arm64-v8a"
        );
        assert_eq!(
            newest.relative_folder(),
            "system-images/android-36.1/google_apis/arm64-v8a/"
        );
        assert_eq!(
            sdk.image(Some("android-36.1"), "arm64-v8a").unwrap().api,
            36
        );
        assert_eq!(
            sdk.image(Some("36"), "arm64-v8a").unwrap().platform,
            "android-36.1"
        );
        assert_eq!(
            sdk.image(Some("35"), "arm64-v8a").unwrap().platform,
            "android-35"
        );
        assert_eq!(
            sdk.image(Some("android-35-ext19"), "arm64-v8a")
                .unwrap()
                .platform,
            "android-35-ext19"
        );
    }

    #[test]
    fn an_image_says_its_version_and_whose_apps_it_runs() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = fake_sdk(folder.path());
        let image = sdk.image(Some("35"), "arm64-v8a").unwrap();
        assert_eq!(image.version(), "15");
        assert_eq!(android_version(99), "API 99");
        // Without a build.prop, the ABI in its folder's name.
        assert_eq!(image.app_abis(), ["arm64-v8a"]);
        let properties = image.folder.join("build.prop");
        fs::write(&properties, "ro.a=b\nro.system.product.cpu.abilist=\n").unwrap();
        assert_eq!(image.app_abis(), ["arm64-v8a"]);
        fs::write(
            &properties,
            "ro.a=b\nro.system.product.cpu.abilist=x86_64, arm64-v8a\n",
        )
        .unwrap();
        assert_eq!(image.app_abis(), ["x86_64", "arm64-v8a"]);
    }

    #[test]
    fn a_named_sdk_folder_must_exist() {
        let error = Sdk::locate(Some(Path::new("/nonexistent/tether-sdk"))).unwrap_err();
        assert!(error.to_string().contains("does not exist"), "{error}");
        assert!(Sdk::locate(Some(Path::new("relative"))).is_err());
    }

    #[test]
    fn chooses_the_image_a_request_names() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = fake_sdk(folder.path());
        let newest = sdk.image(None, "arm64-v8a").unwrap();
        assert_eq!(
            newest.package(),
            "system-images;android-35;google_apis;arm64-v8a"
        );
        assert_eq!(sdk.image(Some("android-34"), "arm64-v8a").unwrap().api, 34);
        assert_eq!(
            sdk.image(
                Some("system-images;android-35;google_apis_playstore;arm64-v8a"),
                "arm64-v8a"
            )
            .unwrap()
            .tag,
            "google_apis_playstore"
        );
        let missing = sdk.image(Some("android-99"), "arm64-v8a").unwrap_err();
        assert!(missing.to_string().contains("Installed: "), "{missing}");
    }
}
