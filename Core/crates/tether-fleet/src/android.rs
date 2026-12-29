use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tether_android_host::sdk::SystemImage;

use crate::doctor::{Check, Status};
use crate::{probe, wsl};
use tether_service::wsl::{Machine, Wsl};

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
    tether_android_host::sdk::host_abi()
}

impl Sdk {
    pub fn locate() -> Self {
        let home = directory("HOME");
        let avds = directory("ANDROID_AVD_HOME")
            .or_else(|| {
                directory("ANDROID_EMULATOR_HOME")
                    .or_else(|| directory("ANDROID_USER_HOME"))
                    .map(|folder| folder.join("avd"))
            })
            .or_else(|| home.map(|folder| folder.join(".android/avd")));
        Self {
            root: tether_android_host::sdk::Sdk::usual_root(),
            avds,
            java: java_home(),
        }
    }

    pub fn has(&self, tool: &str) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| executable(&root.join(tool)))
    }

    /// The phone images installed for this processor, the newest first and of one version the best
    /// first. Reads them the way the Android worker does, so `android-36.1` and `android-35-ext19`
    /// count.
    pub fn phone_images(&self) -> Vec<SystemImage> {
        let (Some(arch), Some(root)) = (abi(), self.root.clone()) else {
            return Vec::new();
        };
        let tags = ["google_apis", "google_apis_playstore", "default"];
        let rank = |image: &SystemImage| tags.iter().position(|tag| *tag == image.tag);
        let mut images = tether_android_host::sdk::Sdk { root }.images(arch);
        images.retain(|image| rank(image).is_some());
        // By platform last, so `android-36.1` comes before `android-36`.
        images.sort_by(|a, b| {
            (b.api.cmp(&a.api))
                .then_with(|| rank(a).cmp(&rank(b)))
                .then_with(|| b.platform.cmp(&a.platform))
        });
        images
    }

    /// The newest phone image installed for this processor, as an SDK package path.
    pub fn phone_image(&self) -> Option<String> {
        self.phone_images().first().map(SystemImage::package)
    }

    /// The lines of `doctor android --serve`: the SDK, adb and emulator, then whether this
    /// machine can run the emulator a hub leases. A worker writes its virtual devices itself and
    /// builds nothing, so the JDK, the command-line tools, aapt and the devices of this user are
    /// left out: a machine without them is ready. Disk space is measured in `folder`. In a
    /// distribution of WSL the lines about it come first.
    pub fn serve_checks(&self, folder: &Path) -> Vec<Check> {
        self.serve_checks_of(Path::new("/"), folder)
    }

    /// The same for the machine described under `root`.
    fn serve_checks_of(&self, root: &Path, folder: &Path) -> Vec<Check> {
        use tether_android_host::check;
        let distribution = wsl::checks(root, self.root.as_deref());
        if Machine::read(root).wsl == Some(Wsl::One) {
            // What follows would advise on a Linux machine, and nothing of it helps here.
            return distribution;
        }
        let mut inputs = check::CheckInputs::new(self.root.clone(), folder);
        inputs.kvm = root.join("dev/kvm");
        inputs.wsl = wsl::distribution(root);
        let worker = check::run(&inputs).into_iter().map(|line| {
            let status = match line.status {
                check::Status::Ok => Status::Ok,
                check::Status::Warning => Status::Warning,
                check::Status::Fail => Status::Fail,
            };
            Check::new(line.id, status, line.message)
        });
        let sdk = self
            .checks()
            .into_iter()
            .filter(|check| matches!(check.id, "sdk" | "adb" | "emulator"));
        // A worker's emulator draws no window.
        let libraries = (self.root.as_ref()).and_then(|sdk| libraries(sdk, Status::Warning));
        distribution
            .into_iter()
            .chain(sdk)
            .chain(libraries)
            .chain(worker)
            .collect()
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
            match (self.phone_image(), abi()) {
                (Some(package), _) => Check::new(
                    "image",
                    Status::Ok,
                    format!("The installed Android phone image is {package}."),
                ),
                (_, Some(arch)) => Check::new(
                    "image",
                    Status::Warning,
                    format!("Install an Android phone system image for {arch} with SDK Manager."),
                ),
                _ => Check::new(
                    "image",
                    Status::Warning,
                    "No supported phone image matches this processor. Use an x86_64 or arm64 host.",
                ),
            },
            Check::optional(
                "avd",
                configured,
                "Found a configured Android virtual device.",
                "Create an Android virtual device in Device Manager or with avdmanager.",
            ),
        ]);
        checks.extend(libraries(root, Status::Fail));
        checks
    }
}

/// The system's own loader, which lists a program's libraries without starting it. `ldd` is a shell
/// script around it: the folder it is told to look in would also decide which libraries that shell
/// loads and runs.
const LOADER: &str = if cfg!(target_arch = "aarch64") {
    "/lib/ld-linux-aarch64.so.1"
} else {
    "/lib64/ld-linux-x86-64.so.2"
};

/// The line about libraries this machine lacks for the emulator in the SDK at `root`, if it does.
/// `windowed` is how bad it is when only the emulator with a window cannot start.
fn libraries(root: &Path, windowed: Status) -> Option<Check> {
    if !cfg!(target_os = "linux") || !Path::new(LOADER).is_file() {
        return None;
    }
    let (status, message) = missing_libraries(root, windowed, ask_loader)?;
    Some(Check::new("emulator_libraries", status, message))
}

/// What the loader says about the libraries of `program`, looking in the folders `own` first.
fn ask_loader(program: &Path, own: &OsStr) -> Option<String> {
    let mut command = probe::command(LOADER);
    command
        // What `ldd` sets. `--list` would stop at the first missing library.
        .env("LD_TRACE_LOADED_OBJECTS", "1")
        .arg("--library-path")
        .arg(own)
        .arg(program);
    probe::read(&mut command, Duration::from_secs(5), 1 << 18).map(|(_, text)| text)
}

/// What the emulator lacks to start on this Linux machine. Its programs are there, but one that is
/// linked to a missing library ends at once. `None` where nothing is missing.
fn missing_libraries(
    root: &Path,
    windowed: Status,
    ask: impl Fn(&Path, &OsStr) -> Option<String>,
) -> Option<(Status, String)> {
    let folder = root.join("emulator");
    let arch = std::env::consts::ARCH;
    let machine = folder.join(format!("qemu/linux-{arch}/qemu-system-{arch}"));
    let mut headless = machine.clone().into_os_string();
    headless.push("-headless");
    // Where the emulator itself looks for the libraries it brings.
    let own = ["lib64", "lib64/qt/lib", "lib64/gles_swiftshader"].map(|name| folder.join(name));
    let own = std::env::join_paths(own).ok()?;
    let lacks = |program: &Path| -> BTreeSet<String> {
        if !executable(program) {
            return BTreeSet::new();
        }
        ask(program, &own)
            .map(|text| not_found(&text).map(str::to_owned).collect())
            .unwrap_or_default()
    };
    let mut missing = lacks(&folder.join("emulator"));
    missing.extend(lacks(Path::new(&headless)));
    let (status, what) = if missing.is_empty() {
        (windowed, "The Android Emulator cannot start with a window")
    } else {
        (Status::Fail, "The Android Emulator cannot start")
    };
    missing.extend(lacks(&machine));
    if missing.is_empty() {
        return None;
    }
    let packages = missing
        .iter()
        .map(|library| debian_package(library))
        .collect::<BTreeSet<_>>();
    let words =
        |set: BTreeSet<String>, between: &str| set.into_iter().collect::<Vec<_>>().join(between);
    Some((
        status,
        format!(
            "{what}: this machine lacks {}. On Ubuntu and Debian: sudo apt install {}.",
            words(missing, ", "),
            words(packages, " ")
        ),
    ))
}

/// The libraries the loader did not find: lines such as `libxkbfile.so.1 => not found`. The names
/// come from the SDK's files and end up in a command to paste, so one that `apt` would read as an
/// option (`-c…`) or as a package to remove (`…-`) is left out.
fn not_found(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter_map(|line| line.trim().strip_suffix("=> not found"))
        .map(str::trim)
        .filter(|name| {
            name.starts_with("lib")
                && name.contains(".so")
                && !name.contains("-.so")
                && !name.ends_with('-')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        })
}

/// The package of a library by Debian's naming rule: `libX11.so.6` is in `libx11-6`.
fn debian_package(library: &str) -> String {
    match library {
        // Parts of one package.
        "libnssutil3.so" | "libsmime3.so" | "libssl3.so" => return "libnss3".into(),
        _ => {}
    }
    let (name, version) = library.split_once(".so").unwrap_or((library, ""));
    let version = version.trim_start_matches('.');
    let between = if version.is_empty() || !name.ends_with(|last: char| last.is_ascii_digit()) {
        ""
    } else {
        "-"
    };
    format!("{name}{between}{version}").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_debian_package_by_its_library() {
        for (library, package) in [
            ("libxkbfile.so.1", "libxkbfile1"),
            ("libX11.so.6", "libx11-6"),
            ("libdbus-1.so.3", "libdbus-1-3"),
            ("libGL.so.1", "libgl1"),
            ("libnss3.so", "libnss3"),
            ("libsmime3.so", "libnss3"),
        ] {
            assert_eq!(debian_package(library), package);
        }
    }

    #[test]
    fn a_name_apt_would_read_as_something_else_is_left_out() {
        let text = "\t-cx.conf => not found\n\tlibfoo-.so => not found\n\tlibfoo.so.1- => not found\n\
                    \tlibfoo.so;id => not found\n\tsudo => not found\n\tlibstdc++.so.6 => not found\n";
        assert_eq!(not_found(text).collect::<Vec<_>>(), ["libstdc++.so.6"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_emulator_that_lacks_a_library_is_not_ready() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let script = |file: &Path, text: &str| {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let arch = std::env::consts::ARCH;
        let headless = format!("emulator/qemu/linux-{arch}/qemu-system-{arch}-headless");
        script(&root.join("emulator/emulator"), "");
        script(&root.join(&headless), "");
        // It finds everything for the launcher and lacks two for the program behind it.
        let (status, message) = missing_libraries(root, Status::Warning, |program, _| {
            Some(if program.ends_with(&headless) {
                "\tlibxkbfile.so.1 => not found\n\tlibX11.so.6 => not found\n\
                 \tlibc.so.6 => /lib/libc.so.6 (0x1)\n"
                    .into()
            } else {
                String::new()
            })
        })
        .unwrap();
        assert_eq!(status, Status::Fail);
        assert!(
            message.contains("lacks libX11.so.6, libxkbfile.so.1.")
                && message.ends_with("sudo apt install libx11-6 libxkbfile1."),
            "{message}"
        );
        assert!(!message.contains(&root.display().to_string()));
        // Only the program with a window lacks them: a worker does without it.
        fs::rename(
            root.join(&headless),
            root.join(headless.trim_end_matches("-headless")),
        )
        .unwrap();
        fs::remove_file(root.join("emulator/emulator")).unwrap();
        let (status, message) = missing_libraries(root, Status::Warning, |_, _| {
            Some("\tlibxkbfile.so.1 => not found\n".into())
        })
        .unwrap();
        assert_eq!(status, Status::Warning);
        assert!(message.contains("with a window"), "{message}");
        let nothing = |answer: Option<String>| {
            missing_libraries(root, Status::Warning, |_, _| answer.clone())
        };
        assert_eq!(nothing(Some(String::new())), None);
        assert_eq!(nothing(None), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_loader_lists_the_libraries_of_a_program_without_starting_it() {
        if !Path::new(LOADER).is_file() {
            return;
        }
        // Started, `ls` would list the folder of the test.
        let text = ask_loader(Path::new("/bin/ls"), OsStr::new("/nonexistent")).unwrap();
        assert!(text.contains("libc.so.6 => "), "{text}");
        assert!(!text.contains("Cargo.toml"), "{text}");
    }

    #[test]
    fn a_distribution_of_windows_gets_its_own_lines_first() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let kernel = root.join("proc/sys/kernel");
        fs::create_dir_all(&kernel).unwrap();
        fs::write(
            kernel.join("osrelease"),
            "6.6.87.2-microsoft-standard-WSL2\n",
        )
        .unwrap();
        let sdk = Sdk {
            root: Some(root.join("sdk")),
            avds: None,
            java: None,
        };
        let found = sdk.serve_checks_of(root, root);
        assert_eq!(found[0].id, "serve_wsl");
        assert_eq!(found[0].status, Status::Warning);
        let line = |id| found.iter().find(|check| check.id == id).unwrap();
        assert_eq!(line("serve_virtual").status, Status::Ok);
        if cfg!(target_os = "linux") {
            let acceleration = line("serve_acceleration");
            assert_eq!(acceleration.status, Status::Fail);
            assert!(acceleration.message.contains("turn systemd on"));
            fs::create_dir_all(root.join("run/systemd/system")).unwrap();
            let found = sdk.serve_checks_of(root, root);
            let acceleration = found.iter().find(|check| check.id == "serve_acceleration");
            assert!(acceleration.unwrap().message.contains(".wslconfig"));
        }
        fs::write(kernel.join("osrelease"), "6.8.0-60-generic\n").unwrap();
        let found = sdk.serve_checks_of(root, root);
        assert!(found.iter().all(|check| check.id != "serve_wsl"));
        fs::write(kernel.join("osrelease"), "4.4.0-26100-Microsoft\n").unwrap();
        let found = sdk.serve_checks_of(root, root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "serve_wsl");
        assert_eq!(found[0].status, Status::Fail);
    }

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
