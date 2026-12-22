//! The closed list of commands. No other file of this crate starts a program, and no function
//! here takes text from a request: only a checked [`Component`], or an identifier read from the
//! same tool's own list.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use crate::Component;
use crate::component::Tag;

/// Free bytes of the disk a folder is on.
pub type FreeSpace = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// Where the vendors' programs and folders are on this machine. A test passes stand-ins.
#[derive(Clone)]
pub struct Tools {
    /// None when Xcode is not installed or not selected.
    pub xcodebuild: Option<PathBuf>,
    pub xcrun: Option<PathBuf>,
    /// `DEVELOPER_DIR` of whoever started Tether, when they chose an Xcode with it.
    pub developer_dir: Option<PathBuf>,
    pub ps: Option<PathBuf>,
    pub sdkmanager: Option<PathBuf>,
    pub sdk_root: Option<PathBuf>,
    pub java_home: Option<PathBuf>,
    /// Folders with the account's own Android virtual devices.
    pub avd_folders: Vec<PathBuf>,
    /// Simulator sets the account uses beside the default one.
    pub simulator_sets: Vec<PathBuf>,
    /// The ABI of the images this machine runs.
    pub abi: Option<&'static str>,
    /// A folder on the disk iOS runtimes are kept on.
    pub ios_disk: PathBuf,
    pub free: FreeSpace,
}

impl fmt::Debug for Tools {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tools").finish_non_exhaustive()
    }
}

fn free_bytes(folder: &Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    Some(disk.f_bavail.saturating_mul(disk.f_frsize))
}

fn folder_variable(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn executable(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
}

fn folders_in(folder: &str) -> impl Iterator<Item = PathBuf> + use<> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(64)
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.into_iter()
}

/// The private folder of the locks, the record and the logs: one per account, on every system
/// and for every build of Tether, because all of them install into the same places and must
/// take turns.
pub fn state_folder() -> Option<PathBuf> {
    folder_variable("HOME").map(|home| home.join(".local/state/tether/components"))
}

impl Tools {
    /// No tools at all, for a Mac that allows nothing. Looks for nothing and runs nothing.
    pub fn none() -> Self {
        Self {
            xcodebuild: None,
            xcrun: None,
            developer_dir: None,
            ps: None,
            sdkmanager: None,
            sdk_root: None,
            java_home: None,
            avd_folders: Vec::new(),
            simulator_sets: Vec::new(),
            abi: None,
            ios_disk: PathBuf::new(),
            free: Arc::new(|_| None),
        }
    }

    /// The tools of this machine, from the same environment variables the vendors use.
    pub fn locate() -> Self {
        let home = folder_variable("HOME");
        let mac = cfg!(target_os = "macos");
        let developer_dir = folder_variable("DEVELOPER_DIR").filter(|_| mac);
        // The programs in /usr/bin ask to install the command line tools when no Xcode is
        // selected, so they run only when one is.
        let selected = developer_dir.clone().or_else(|| {
            let mut ask = clean(Path::new("/usr/bin/xcode-select"));
            ask.arg("--print-path");
            let output = mac.then(|| ask.output().ok()).flatten()?;
            Some(PathBuf::from(String::from_utf8(output.stdout).ok()?.trim()))
        });
        let xcode = selected
            .is_some_and(|dir| dir.is_absolute() && executable(&dir.join("usr/bin/xcodebuild")));
        let sdk_root = folder_variable("ANDROID_HOME")
            .or_else(|| folder_variable("ANDROID_SDK_ROOT"))
            .or_else(|| {
                let usual = if mac {
                    "Library/Android/sdk"
                } else {
                    "Android/Sdk"
                };
                home.as_ref().map(|home| home.join(usual))
            })
            .filter(|root| root.is_dir());
        let sdkmanager = sdk_root
            .iter()
            .map(|root| root.join("cmdline-tools/latest/bin/sdkmanager"))
            .chain([
                PathBuf::from("/opt/homebrew/bin/sdkmanager"),
                PathBuf::from("/usr/local/bin/sdkmanager"),
            ])
            .find(|file| executable(file));
        let java_home = folder_variable("JAVA_HOME")
            .into_iter()
            .chain([PathBuf::from(
                "/Applications/Android Studio.app/Contents/jbr/Contents/Home",
            )])
            .chain(
                folders_in("/Library/Java/JavaVirtualMachines")
                    .map(|folder| folder.join("Contents/Home")),
            )
            .chain(folders_in("/usr/lib/jvm"))
            .find(|folder| executable(&folder.join("bin/java")));
        let mut avd_folders: Vec<PathBuf> = [
            folder_variable("ANDROID_AVD_HOME"),
            folder_variable("ANDROID_USER_HOME").map(|folder| folder.join("avd")),
            home.as_ref().map(|home| home.join(".android/avd")),
        ]
        .into_iter()
        .flatten()
        .collect();
        avd_folders.dedup();
        Self {
            xcodebuild: xcode.then(|| "/usr/bin/xcodebuild".into()),
            xcrun: xcode.then(|| "/usr/bin/xcrun".into()),
            developer_dir,
            ps: mac.then(|| "/bin/ps".into()),
            sdkmanager,
            sdk_root,
            java_home,
            avd_folders,
            simulator_sets: folder_variable("TETHER_SIM_DEVICE_SET")
                .into_iter()
                .collect(),
            abi: match std::env::consts::ARCH {
                "aarch64" => Some("arm64-v8a"),
                "x86_64" => Some("x86_64"),
                _ => None,
            },
            ios_disk: "/Library".into(),
            free: Arc::new(free_bytes),
        }
    }

    fn xcode(&self, program: Option<&PathBuf>) -> Option<Command> {
        let mut command = clean(program?);
        if let Some(folder) = &self.developer_dir {
            command.env("DEVELOPER_DIR", folder);
        }
        Some(command)
    }

    /// `xcodebuild -downloadPlatform iOS -buildVersion <version>`
    pub(crate) fn download_ios(&self, component: &Component) -> Option<Command> {
        let mut command = self.xcode(self.xcodebuild.as_ref())?;
        command
            .args(["-downloadPlatform", "iOS", "-buildVersion"])
            .arg(component.version());
        Some(command)
    }

    /// `xcrun simctl runtime list -j`
    pub(crate) fn ios_runtimes(&self) -> Option<Command> {
        let mut command = self.xcode(self.xcrun.as_ref())?;
        command.args(["simctl", "runtime", "list", "-j"]);
        Some(command)
    }

    /// `xcrun simctl [--set <folder>] list devices --json`; the folder is one Tether or this
    /// account keeps simulators in.
    pub(crate) fn ios_devices(&self, set: Option<&Path>) -> Option<Command> {
        let mut command = self.xcode(self.xcrun.as_ref())?;
        command.arg("simctl");
        if let Some(set) = set {
            command.arg("--set").arg(set);
        }
        command.args(["list", "devices", "--json"]);
        Some(command)
    }

    /// `xcrun simctl runtime delete <identifier>`; the identifier comes from `runtime list`.
    pub(crate) fn delete_ios(&self, image: &crate::ios::ImageId) -> Option<Command> {
        let mut command = self.xcode(self.xcrun.as_ref())?;
        command.args(["simctl", "runtime", "delete", image.as_str()]);
        Some(command)
    }

    /// `ps -axww -o comm=`: the programs that run now, to see simulators of any set and account.
    pub(crate) fn processes(&self) -> Option<Command> {
        let mut command = clean(self.ps.as_ref()?);
        command.args(["-axww", "-o", "comm="]);
        Some(command)
    }

    /// `sdkmanager --sdk_root=<the SDK> --install <image>`
    pub(crate) fn install_android(&self, component: &Component) -> Option<Command> {
        self.sdkmanager("--install", component)
    }

    /// `sdkmanager --sdk_root=<the SDK> --uninstall <image>`
    pub(crate) fn uninstall_android(&self, component: &Component) -> Option<Command> {
        self.sdkmanager("--uninstall", component)
    }

    fn sdkmanager(&self, action: &str, component: &Component) -> Option<Command> {
        let (root, java) = (self.sdk_root.as_ref()?, self.java_home.as_ref()?);
        let mut root_option = OsString::from("--sdk_root=");
        root_option.push(root);
        let mut command = clean(self.sdkmanager.as_ref()?);
        command
            .env("ANDROID_HOME", root)
            .env("ANDROID_SDK_ROOT", root)
            .env("JAVA_HOME", java)
            .arg(root_option)
            .arg(action)
            .arg(image_package(component, self.abi?)?);
        Some(command)
    }
}

/// `system-images;android-35;google_apis;arm64-v8a`
fn image_package(component: &Component, abi: &str) -> Option<String> {
    let tag: Tag = component.tag()?;
    Some(format!(
        "system-images;android-{};{};{abi}",
        component.version(),
        tag.as_str()
    ))
}

/// A command with nothing of Tether's environment but what the vendors' tools need, so that no
/// token reaches them.
fn clean(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir("/");
    for key in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    // The output is read by programs.
    command
        .env("LANG", "en_US.UTF-8")
        .env("LC_ALL", "en_US.UTF-8");
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Platform;

    fn words(command: Command) -> Vec<String> {
        assert!(
            command
                .get_envs()
                .all(|(key, _)| { !key.to_string_lossy().starts_with("TETHER") })
        );
        command
            .get_args()
            .map(|word| word.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_commands_are_fixed_and_hold_only_checked_values() {
        let mut tools = Tools::none();
        tools.xcodebuild = Some("/x/xcodebuild".into());
        tools.xcrun = Some("/x/xcrun".into());
        tools.sdkmanager = Some("/x/sdkmanager".into());
        tools.sdk_root = Some("/x/sdk".into());
        tools.java_home = Some("/x/java".into());
        tools.abi = Some("arm64-v8a");
        let ios = Component::parse(Platform::Ios, "26.1", None).unwrap();
        let android = Component::parse(Platform::Android, "35", Some("aosp_atd")).unwrap();
        assert_eq!(
            words(tools.download_ios(&ios).unwrap()),
            ["-downloadPlatform", "iOS", "-buildVersion", "26.1"]
        );
        assert_eq!(
            words(tools.install_android(&android).unwrap()),
            [
                "--sdk_root=/x/sdk",
                "--install",
                "system-images;android-35;aosp_atd;arm64-v8a"
            ]
        );
        assert_eq!(
            words(tools.uninstall_android(&android).unwrap())[1],
            "--uninstall"
        );
        // The wrong platform makes no command at all.
        assert!(tools.install_android(&ios).is_none());
    }
}
