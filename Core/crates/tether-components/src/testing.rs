//! Stand-ins for `xcodebuild`, `simctl`, `sdkmanager` and `ps`, for the tests of this crate and
//! of those that use it. They are small shell scripts that keep their state in one folder, so a
//! test never reaches a real tool.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::Tools;

/// The processor whose images this machine runs, as the programs under test find it themselves.
pub const ABI: &str = if cfg!(target_arch = "x86_64") {
    "x86_64"
} else {
    "arm64-v8a"
};

/// Before each script: a wait that also ends when the test has removed its folder.
const COMMON: &str =
    r#"wait_for_go() { while [ -d "$S" ] && [ ! -f "$S/go" ]; do sleep 0.05; done; }"#;

const XCRUN: &str = r#"
echo "xcrun $*" >> "$S/calls"
case "$*" in
"simctl runtime list -j")
  [ -f "$S/list-hangs" ] && wait_for_go
  printf '{'; comma=
  for f in "$S"/runtimes/*; do
    [ -f "$f" ] || continue
    printf '%s"%s":' "$comma" "$(basename "$f")"; cat "$f"; comma=,
  done
  printf '}' ;;
"simctl list devices --json") cat "$S/devices.json" ;;
"simctl --set "*" list devices --json") cat "$3/devices.json" ;;
"simctl runtime delete "*)
  [ -f "$S/delete-fails" ] && { echo "secret tool output"; exit 1; }
  [ -f "$S/delete-slow" ] && wait_for_go
  echo "Deleting"
  rm "$S/runtimes/$4" ;;
*) echo "unexpected"; exit 64 ;;
esac
"#;

/// A left-behind installation goes on although nobody reads its output any more, so a closed pipe
/// must not end the script. The shell itself writes there too, when the `kill` below ends its child.
const XCODEBUILD: &str = r#"
trap '' PIPE
echo "xcodebuild $*" >> "$S/calls"
[ "$1 $2 $3 $#" = "-downloadPlatform iOS -buildVersion 4" ] || exit 64
case "$4" in [0-9]*) ;; *) exit 64 ;; esac
mode=$(cat "$S/mode" 2>/dev/null)
echo "Finding content..."
case "$mode" in
fail) echo "secret tool output"; exit 1 ;;
full) echo "write failed: No space left on device"; exit 1 ;;
unknown) echo "iOS $4 is not available for download."; exit 70 ;;
silent) exit 0 ;;
slow|slow-fail)
  printf 'Downloading iOS %s: 41.5%% (1 GB of 8 GB)\r' "$4"
  sh -c 'while [ -d "${0%/*}" ]; do sleep 0.1; done' "$S/child" &
  echo $! > "$S/child"
  wait_for_go
  kill $!
  [ "$mode" = slow-fail ] && { echo "secret tool output"; exit 1; } ;;
esac
n=$(( $(cat "$S/count" 2>/dev/null || echo 0) + 1 )); echo $n > "$S/count"
id=$(printf '00000000-0000-4000-9000-%012d' $n)
cat > "$S/new" <<J
{"build":"23B$n","deletable":true,"mountPath":"$S/Volumes/$n","platformIdentifier":"com.apple.platform.iphonesimulator","runtimeIdentifier":"com.apple.CoreSimulator.SimRuntime.iOS-$(echo $4 | tr . -)","sizeBytes":7000000000,"state":"Ready","version":"$4"}
J
mv "$S/new" "$S/runtimes/$id"
echo "Done"
"#;

const SDKMANAGER: &str = r#"
echo "sdkmanager $*" >> "$S/calls"
[ $# = 3 ] || exit 64
root=${1#--sdk_root=}
folder=$root/$(echo "$3" | tr ';' '/')
if [ "$2" = --uninstall ]; then rm -r "$folder"; exit; fi
[ "$2" = --install ] || exit 64
mode=$(cat "$S/mode" 2>/dev/null)
case "$mode" in
fail) echo "secret tool output"; exit 1 ;;
unknown) echo "Warning: Failed to find package '$3'"; exit 1 ;;
esac
if [ -f "$S/licence" ]; then
  echo "License $(cat "$S/licence"):"; echo "----"; echo "terms"; printf 'Accept? (y/N): '
  read -r answer
  [ "$answer" = y ] || { echo "Skipping following packages as the license is not accepted:"; exit 1; }
  rm "$S/licence"
fi
mkdir -p "$folder"
echo image > "$folder/system.img"
echo "Pkg.Revision=3" > "$folder/source.properties"
echo "[=====     ] 35% Unzipping..."
[ "$mode" = slow ] && wait_for_go
echo "<x/>" > "$folder/package.xml"
"#;

const PS: &str = r#"cat "$S/processes" 2>/dev/null; exit 0"#;

/// One folder of stand-ins. The caller owns (and removes) the folder it is made in.
#[derive(Clone, Debug)]
pub struct StandIns {
    folder: PathBuf,
    free: Arc<AtomicU64>,
}

impl StandIns {
    pub fn new(parent: &Path) -> Self {
        let folder = fs::canonicalize(parent).unwrap().join("tools");
        for name in [
            "runtimes",
            "sdk/system-images",
            "sdk/cmdline-tools/latest/bin",
            "avd",
            "java/bin",
            "developer/usr/bin",
        ] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::write(folder.join("devices.json"), r#"{"devices":{}}"#).unwrap();
        for (name, script) in [
            ("xcrun", XCRUN),
            ("xcodebuild", XCODEBUILD),
            ("sdkmanager", SDKMANAGER),
            ("ps", PS),
            // The same programs where the environment of a real command names them:
            // ANDROID_HOME, JAVA_HOME and DEVELOPER_DIR.
            ("sdk/cmdline-tools/latest/bin/sdkmanager", SDKMANAGER),
            ("java/bin/java", "exit 0"),
            ("developer/usr/bin/xcodebuild", XCODEBUILD),
            ("developer/usr/bin/simctl", r#"exec "$S/xcrun" simctl "$@""#),
        ] {
            let file = folder.join(name);
            let text = format!("#!/bin/sh\nS='{}'\n{COMMON}\n{script}", folder.display());
            fs::write(&file, text).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            folder,
            free: Arc::new(AtomicU64::new(500_000_000_000)),
        }
    }

    pub fn tools(&self) -> Tools {
        let file = |name: &str| Some(self.folder.join(name));
        let free = Arc::clone(&self.free);
        Tools {
            xcodebuild: file("xcodebuild"),
            xcrun: file("xcrun"),
            developer_dir: None,
            ps: file("ps"),
            sdkmanager: file("sdkmanager"),
            sdk_root: file("sdk"),
            java_home: file("java"),
            avd_folders: vec![self.folder.join("avd")],
            simulator_sets: Vec::new(),
            abi: Some(ABI),
            ios_disk: self.folder.clone(),
            free: Arc::new(move |_| Some(free.load(Ordering::SeqCst))),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn set_free(&self, bytes: u64) {
        self.free.store(bytes, Ordering::SeqCst);
    }

    /// How the installers behave: `slow` (until [`StandIns::go`]), `slow-fail` (the same,
    /// then it fails), `fail`, `full`, `unknown`, `silent`, or empty for an installation that works.
    pub fn mode(&self, mode: &str) {
        fs::write(self.folder.join("mode"), mode).unwrap();
    }

    /// What `simctl` does until [`StandIns::go`]: `list-hangs` or `delete-slow`; and always:
    /// `delete-fails`.
    pub fn simctl(&self, flag: &str) {
        fs::write(self.folder.join(flag), "").unwrap();
    }

    pub fn go(&self) {
        fs::write(self.folder.join("go"), "").unwrap();
    }

    pub fn ask_licence(&self, id: &str) {
        fs::write(self.folder.join("licence"), id).unwrap();
    }

    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.folder.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The calls that change something.
    pub fn changes(&self) -> Vec<String> {
        let mut calls = self.calls();
        calls.retain(|call| !call.contains(" list "));
        calls
    }

    /// Waits until a call that starts with `words` was made.
    pub fn wait_for_call(&self, words: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.calls().iter().any(|call| call.starts_with(words)) {
            assert!(Instant::now() < deadline, "no call of {words}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until a `slow` iOS installation has said how far it is and prints nothing more.
    pub fn wait_for_download(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !fs::read_to_string(self.folder.join("child"))
            .is_ok_and(|pid| pid.trim().parse::<u32>().is_ok())
        {
            assert!(Instant::now() < deadline, "no download began");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A runtime somebody else installed.
    pub fn add_runtime(&self, id: &str, version: &str, state: &str) {
        let identifier = version.replace('.', "-");
        let text = format!(
            r#"{{"build":"22F77","deletable":true,"mountPath":"{}/Volumes/other","platformIdentifier":"com.apple.platform.iphonesimulator","runtimeIdentifier":"com.apple.CoreSimulator.SimRuntime.iOS-{identifier}","sizeBytes":6000000000,"state":"{state}","version":"{version}"}}"#,
            self.folder.display()
        );
        fs::write(self.folder.join("runtimes").join(id), text).unwrap();
    }

    /// `count` simulators for an iOS version, in the default set or in `set`.
    pub fn simulators(&self, set: Option<&Path>, version: &str, count: usize) {
        let folder = set.unwrap_or(&self.folder);
        fs::create_dir_all(folder).unwrap();
        let device = r#"{"udid":"00000000-0000-0000-0000-00000000A001"}"#;
        let text = format!(
            r#"{{"devices":{{"com.apple.CoreSimulator.SimRuntime.iOS-{}":[{}]}}}}"#,
            version.replace('.', "-"),
            vec![device; count].join(",")
        );
        fs::write(folder.join("devices.json"), text).unwrap();
    }

    /// A virtual device that uses the image of a level with `google_apis`.
    pub fn emulator(&self, folder: Option<&Path>, name: &str, level: u16) {
        let device = folder
            .map_or_else(|| self.folder.join("avd"), Path::to_owned)
            .join(format!("{name}.avd"));
        fs::create_dir_all(&device).unwrap();
        let text = format!("image.sysdir.1=system-images/android-{level}/google_apis/{ABI}/\n");
        fs::write(device.join("config.ini"), text).unwrap();
    }
}
