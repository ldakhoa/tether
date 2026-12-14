use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::doctor::Check;

pub struct Sdk {
    pub root: Option<PathBuf>,
    pub avds: Option<PathBuf>,
    pub java: Option<PathBuf>,
}

fn directory(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn executable(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

fn children(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

fn java_home() -> Option<PathBuf> {
    let mac = Path::new("/Library/Java/JavaVirtualMachines");
    directory("JAVA_HOME")
        .into_iter()
        .chain([PathBuf::from(
            "/Applications/Android Studio.app/Contents/jbr/Contents/Home",
        )])
        .chain(children(mac).map(|folder| folder.join("Contents/Home")))
        .chain(children(Path::new("/usr/lib/jvm")))
        .find(|folder| {
            executable(&folder.join("bin/java")) && executable(&folder.join("bin/javac"))
        })
}

pub fn avd_config(ini: &Path) -> bool {
    use rustix::fs::{Mode, OFlags, open};
    let Ok(file) = open(
        ini,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW,
        Mode::empty(),
    ) else {
        return false;
    };
    let file = fs::File::from(file);
    if !file
        .metadata()
        .is_ok_and(|info| info.is_file() && info.len() <= 65536)
    {
        return false;
    }
    let mut text = String::new();
    if file.take(65536).read_to_string(&mut text).is_err() {
        return false;
    }
    text.lines().any(|line| {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let path = Path::new(value.trim());
        let folder = match key.trim() {
            "path" if path.is_absolute() => path.to_owned(),
            "path.rel" if path.is_relative() => {
                let Some(parent) = ini.parent().and_then(Path::parent) else {
                    return false;
                };
                parent.join(path)
            }
            _ => return false,
        };
        folder.join("config.ini").is_file()
    })
}

pub fn abi() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("arm64-v8a"),
        "x86_64" => Some("x86_64"),
        _ => None,
    }
}

impl Sdk {
    pub fn locate() -> Self {
        let home = directory("HOME");
        let default = if cfg!(target_os = "macos") {
            "Library/Android/sdk"
        } else {
            "Android/Sdk"
        };
        let roots = [
            directory("ANDROID_HOME"),
            directory("ANDROID_SDK_ROOT"),
            home.as_ref().map(|folder| folder.join(default)),
        ];
        let mut candidates = roots.iter().flatten();
        let root = candidates
            .clone()
            .find(|root| executable(&root.join("emulator/emulator")))
            .or_else(|| candidates.clone().find(|root| root.is_dir()))
            .or_else(|| candidates.next())
            .cloned();
        let avds = directory("ANDROID_AVD_HOME")
            .or_else(|| {
                directory("ANDROID_EMULATOR_HOME")
                    .or_else(|| directory("ANDROID_USER_HOME"))
                    .map(|folder| folder.join("avd"))
            })
            .or_else(|| home.map(|folder| folder.join(".android/avd")));
        Self {
            root,
            avds,
            java: java_home(),
        }
    }

    pub fn has(&self, tool: &str) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| executable(&root.join(tool)))
    }

    pub fn phone_image(&self) -> Option<String> {
        let arch = abi()?;
        let images = self.root.as_ref()?.join("system-images");
        let tags = ["default", "google_apis_playstore", "google_apis"];
        children(&images)
            .filter_map(|folder| {
                let api = folder
                    .file_name()?
                    .to_str()?
                    .strip_prefix("android-")?
                    .parse::<u32>()
                    .ok()?;
                if folder != images.join(format!("android-{api}")) {
                    return None;
                }
                let tag = tags
                    .iter()
                    .rev()
                    .find(|tag| folder.join(tag).join(arch).join("system.img").is_file())?;
                Some((api, format!("system-images;android-{api};{tag};{arch}")))
            })
            .max_by_key(|(api, _)| *api)
            .map(|(_, package)| package)
    }

    pub fn checks(&self) -> Vec<Check> {
        let mut checks = vec![
            Check::required(
                "jdk",
                self.java.is_some(),
                "Found a JDK.",
                "Install a JDK or set JAVA_HOME to a JDK with java and javac.",
            ),
            Check::required(
                "sdk",
                self.root.as_ref().is_some_and(|root| root.is_dir()),
                "Found the Android SDK directory.",
                "Install the Android SDK or set ANDROID_HOME to its directory.",
            ),
        ];
        let Some(root) = self.root.as_ref().filter(|root| root.is_dir()) else {
            return checks;
        };
        let tools = ["sdkmanager", "avdmanager"]
            .iter()
            .all(|tool| self.has(&format!("cmdline-tools/latest/bin/{tool}")));
        let aapt = children(&root.join("build-tools")).any(|dir| executable(&dir.join("aapt")));
        let configured = self.avds.as_ref().is_some_and(|folder| {
            children(folder)
                .any(|file| file.extension().is_some_and(|ext| ext == "ini") && avd_config(&file))
        });
        checks.extend([
            Check::required(
                "cmdline_tools",
                tools,
                "Found sdkmanager and avdmanager.",
                "Install Android SDK Command-line Tools (latest) in cmdline-tools/latest.",
            ),
            Check::required(
                "adb",
                self.has("platform-tools/adb"),
                "Found adb.",
                "Install Android SDK Platform-Tools for adb.",
            ),
            Check::required(
                "emulator",
                self.has("emulator/emulator"),
                "Found the Android Emulator.",
                "Install the Android Emulator in SDK Manager.",
            ),
            Check::required(
                "aapt",
                aapt,
                "Found aapt.",
                "Install Android SDK Build-Tools for aapt.",
            ),
            Check::optional(
                "image",
                self.phone_image().is_some(),
                "Found a phone system image for this architecture.",
                "Install an Android phone system image matching the host architecture.",
            ),
            Check::optional(
                "avd",
                configured,
                "Found a configured Android virtual device.",
                "Create an Android virtual device in Device Manager or with avdmanager.",
            ),
        ]);
        checks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::Status;

    #[test]
    fn checks_require_executables_and_do_not_credit_dangling_device_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let avds = root.join("avd");
        fs::create_dir_all(&avds).unwrap();
        let sdk = Sdk {
            root: Some(root.to_owned()),
            avds: Some(avds.clone()),
            java: None,
        };
        for tool in [
            "cmdline-tools/latest/bin/sdkmanager",
            "cmdline-tools/latest/bin/avdmanager",
            "platform-tools/adb",
            "emulator/emulator",
            "build-tools/35.0.0/aapt",
        ] {
            let file = root.join(tool);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "").unwrap();
            assert!(!sdk.has(tool));
            fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let ini = avds.join("Example.ini");
        fs::write(&ini, "path.rel=avd/Example.avd\n").unwrap();
        let checks = sdk.checks();
        assert_eq!(
            checks
                .iter()
                .filter(|check| check.status == Status::Fail)
                .count(),
            1
        );
        assert_eq!(
            checks
                .iter()
                .filter(|check| check.status == Status::Warning)
                .count(),
            2
        );
        fs::create_dir(avds.join("Example.avd")).unwrap();
        fs::write(avds.join("Example.avd/config.ini"), "").unwrap();
        assert!(avd_config(&ini));
        fs::write(&ini, vec![0; 65537]).unwrap();
        assert!(!avd_config(&ini));
    }
}
