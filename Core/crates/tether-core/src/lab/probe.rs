//! The real [`PhoneProbe`]: `xcrun devicectl` for iPhones and iPads, `adb` for Android phones,
//! and the readers of their output. The readers are tested on recorded output; nothing in the
//! tests runs either tool.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::process::Command;
use tokio::task::JoinSet;

use super::{
    Attached, Condition, Connection, Form, LabPlatform, Marks, PhoneProbe, Scope, Sighting,
};

const TIMEOUT: Duration = Duration::from_secs(30);
/// More output than any listing of a lab's phones.
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

// MARK: devicectl

/// The phones in `devicectl list devices --json-output`, with each one's lock state from
/// `lock(id)` (`devicectl device info lockState`). Macs, watches, TVs and headsets are left out;
/// simulators are kept and marked, so that enrollment can refuse them by name.
pub fn devicectl_devices(listing: &Value, lock: impl Fn(&str) -> Option<bool>) -> Vec<Attached> {
    let Some(devices) = listing["result"]["devices"].as_array() else {
        return Vec::new();
    };
    devices
        .iter()
        .filter_map(|device| devicectl_device(device, &lock))
        .collect()
}

fn text<'a>(value: &'a Value, paths: &[&[&str]]) -> Option<&'a str> {
    paths.iter().find_map(|path| {
        path.iter()
            .try_fold(value, |value, key| value.get(*key))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    })
}

fn devicectl_device(device: &Value, lock: &impl Fn(&str) -> Option<bool>) -> Option<Attached> {
    let id = device["identifier"].as_str().filter(|id| !id.is_empty())?;
    let kind = text(
        device,
        &[
            &["properties", "hardware", "deviceType"],
            &["hardwareProperties", "deviceType"],
        ],
    )
    .unwrap_or_default()
    .to_ascii_lowercase();
    let form = match kind.as_str() {
        "iphone" | "ipod" => Form::Phone,
        "ipad" => Form::Tablet,
        _ => return None,
    };
    let reality = text(
        device,
        &[
            &["properties", "hardware", "reality"],
            &["hardwareProperties", "reality"],
        ],
    );
    let virtual_device = reality == Some("simulated")
        || device["visibilityClass"] == "simulators"
        || device["properties"]["state"]["visibilityClass"] == "simulators";
    let hardware = text(
        device,
        &[
            &["properties", "hardware", "udid"],
            &["hardwareProperties", "udid"],
        ],
    )
    .map(str::to_owned);
    let transport = text(
        device,
        &[
            &["properties", "connection", "transportType"],
            &["connectionProperties", "transportType"],
        ],
    );
    let pairing = text(
        device,
        &[
            &["properties", "connection", "pairingState"],
            &["connectionProperties", "pairingState"],
        ],
    );
    let connection_state = text(device, &[&["properties", "connection", "state"]]);
    // A paired phone that is not here now is not attached.
    if !virtual_device && (transport.is_none() || connection_state == Some("unavailable")) {
        return None;
    }
    let connection = match transport {
        Some("localNetwork") => Connection::Network,
        _ => Connection::Usb,
    };
    let developer = device["properties"]["state"]["developerModeStatus"]
        .as_str()
        .or_else(|| {
            device["properties"]["state"]["developerModeStatus"]
                .as_object()
                .and_then(|object| object.keys().next().map(String::as_str))
        })
        .or_else(|| device["deviceProperties"]["developerModeStatus"].as_str());
    let condition = if pairing.is_some_and(|pairing| pairing != "paired") {
        Condition::Untrusted
    } else if developer.is_some_and(|status| status != "enabled") {
        Condition::DeveloperModeOff
    } else {
        match lock(id) {
            Some(true) => Condition::Locked,
            Some(false) => Condition::Ready,
            None if virtual_device => Condition::Ready,
            None => Condition::Unknown,
        }
    };
    let os = text(
        device,
        &[
            &["properties", "software", "osVersionNumber", "stringValue"],
            &["deviceProperties", "osVersionNumber"],
        ],
    )
    .or_else(|| device["properties"]["software"]["osVersionNumber"].as_str())
    .unwrap_or_default();
    let model = text(
        device,
        &[
            &["properties", "hardware", "marketingName"],
            &["hardwareProperties", "marketingName"],
            &["properties", "hardware", "productType"],
            &["hardwareProperties", "productType"],
        ],
    )
    .unwrap_or(if form == Form::Tablet {
        "iPad"
    } else {
        "iPhone"
    });
    let address = (connection == Connection::Network)
        .then(|| {
            text(
                device,
                &[
                    &["properties", "connection", "tunnelIPAddressString"],
                    &["connectionProperties", "tunnelIPAddress"],
                ],
            )
            .map(str::to_owned)
        })
        .flatten();
    Some(Attached {
        id: id.to_owned(),
        platform: LabPlatform::Ios,
        hardware,
        address,
        connection,
        model: model.to_owned(),
        os: os.to_owned(),
        abis: Vec::new(),
        form,
        condition,
        virtual_device,
    })
}

/// `devicectl device info lockState`: whether the phone is locked now (`passcodeRequired`).
pub fn devicectl_locked(lock_state: &Value) -> Option<bool> {
    lock_state["result"]["passcodeRequired"].as_bool()
}

/// The apps a cleanup may remove, from `devicectl device info apps`: the ones developer tools
/// installed (`builtByDeveloper`). Apps from the App Store or TestFlight are never among them.
/// Fails when one has an ID it could not be uninstalled by: left out, it would stay unnoticed.
pub fn devicectl_developer_apps(apps: &Value) -> Result<Vec<String>, String> {
    apps["result"]["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|app| app["builtByDeveloper"] == true && app["removable"] != false)
        .map(|app| removable(app["bundleIdentifier"].as_str().unwrap_or_default()))
        .collect()
}

fn removable(app: &str) -> Result<String, String> {
    if crate::tools::call::exact_app_id(app) {
        Ok(app.to_owned())
    } else {
        Err("unusual_app_id".into())
    }
}

// MARK: adb

/// One line of `adb devices -l`: the serial and the state word.
pub fn adb_serials(listing: &str) -> Vec<(String, String)> {
    listing
        .lines()
        .filter(|line| !line.starts_with("List of devices") && !line.starts_with('*'))
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            Some((words.next()?.to_owned(), words.next()?.to_owned()))
        })
        .collect()
}

/// The script run on each Android phone: its properties, one per line.
pub const ADB_PROBE: &str = "echo mfr=$(getprop ro.product.manufacturer); \
     echo model=$(getprop ro.product.model); \
     echo rel=$(getprop ro.build.version.release); \
     echo abi=$(getprop ro.product.cpu.abilist); \
     echo ser=$(getprop ro.serialno); \
     echo char=$(getprop ro.build.characteristics); \
     echo qemu=$(getprop ro.kernel.qemu); \
     echo bqemu=$(getprop ro.boot.qemu); \
     echo hw=$(getprop ro.hardware); \
     echo lock=$(dumpsys window 2>/dev/null | grep -c -E 'mDreamingLockscreen=true|mShowingLockscreen=true|isKeyguardShowing=true')";

/// One Android phone from its `adb` serial, the state word `adb devices` gave, and the output
/// of [`ADB_PROBE`] (None when it could not run).
pub fn adb_device(serial: &str, state: &str, probe: Option<&str>) -> Attached {
    let field = |name: &str| {
        probe
            .into_iter()
            .flat_map(str::lines)
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .map(str::trim)
            .unwrap_or_default()
    };
    // `192.0.2.4:5555` and mDNS names (`adb-…._adb-tls-connect._tcp`) are network connections.
    let network = serial.contains(':') || serial.contains("._adb-tls-");
    let manufacturer = field("mfr");
    let model = field("model");
    let model = if model.is_empty() {
        "Android phone".to_owned()
    } else if !manufacturer.is_empty()
        && !model
            .to_ascii_lowercase()
            .contains(&manufacturer.to_ascii_lowercase())
    {
        format!("{manufacturer} {model}")
    } else {
        model.to_owned()
    };
    let condition = match state {
        "device" if field("lock").parse::<u32>().is_ok_and(|n| n > 0) => Condition::Locked,
        "device" if probe.is_some() => Condition::Ready,
        "device" => Condition::Unknown,
        "unauthorized" | "authorizing" | "no" => Condition::DebuggingNotAllowed,
        _ => Condition::Unknown,
    };
    let hardware = Some(field("ser"))
        .filter(|serial| !serial.is_empty() && *serial != "unknown")
        .map(str::to_owned)
        // A phone on a cable that does not name its serial number goes by its `adb` serial. One
        // that could not be asked at all (not authorized, say) says nothing about its hardware.
        .or_else(|| (!network && probe.is_some()).then(|| serial.to_owned()));
    Attached {
        id: serial.to_owned(),
        platform: LabPlatform::Android,
        hardware,
        address: network.then(|| serial.to_owned()),
        connection: if network {
            Connection::Network
        } else {
            Connection::Usb
        },
        model,
        os: field("rel").to_owned(),
        abis: field("abi")
            .split(',')
            .map(str::trim)
            .filter(|abi| !abi.is_empty())
            .take(8)
            .map(str::to_owned)
            .collect(),
        form: if field("char").contains("tablet") {
            Form::Tablet
        } else {
            Form::Phone
        },
        condition,
        virtual_device: serial.starts_with("emulator-")
            || field("qemu") == "1"
            || field("bqemu") == "1"
            || matches!(field("hw"), "ranchu" | "goldfish")
            || field("char")
                .split(',')
                .any(|word| word.trim() == "emulator"),
    }
}

/// The user-installed packages in `pm list packages -3`. Fails as
/// [`devicectl_developer_apps`] does.
pub fn adb_user_packages(listing: &str) -> Result<Vec<String>, String> {
    listing
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .map(removable)
        .collect()
}

/// When each package was first installed for the phone's first user, in milliseconds since 1970,
/// from `dumpsys package --checkin packages`. The plain dump gives this time in the phone's time
/// zone and prints text that apps choose (their version name); this one does neither.
///
/// Android 10 to 12 print it in the package's own line:
/// `pkg,<name>,<app ID>,<version>,<first install>,<last update>,<installer>`.
/// Android 13 and later print it for each user, after that line:
/// `pkg,<name>,<app ID>,<version>,<last update>,<installer>,<source>` and
/// `pkg-usr,<user>,<flags>,<enabled>,<disabled by>,<first install>,`.
///
/// None when a package or its time is listed twice: then it is not known which one is right.
pub fn adb_install_times(dump: &str) -> Option<BTreeMap<String, i64>> {
    let mut times = BTreeMap::new();
    let mut names = HashSet::new();
    let mut package = None;
    for line in dump.lines() {
        let fields: Vec<&str> = line.trim_end_matches('\r').split(',').collect();
        let (name, time) = match fields[..] {
            ["pkg", name, _, _, first, last, _, ..] => {
                if !names.insert(name) {
                    return None;
                }
                package = Some(name);
                if last.parse::<i64>().is_err() {
                    continue;
                }
                (name, first)
            }
            ["pkg-usr", "0", _, _, _, first, _, ..] => (package?, first),
            ["pkg-usr" | "pkg-splt", ..] => continue,
            _ => {
                package = None;
                continue;
            }
        };
        if times.insert(name.to_owned(), time.parse().ok()?).is_some() {
            return None;
        }
    }
    Some(times)
}

/// Whether `pm list users` names anyone besides the phone's first user (`UserInfo{0:…}`), such
/// as a work profile. None when it does not list users.
pub fn adb_other_users(listing: &str) -> Option<bool> {
    let users: Vec<u32> = listing
        .lines()
        .filter_map(|line| line.trim().strip_prefix("UserInfo{"))
        .map(|user| user.split(':').next()?.parse::<u32>().ok())
        .collect::<Option<_>>()?;
    users
        .contains(&0)
        .then(|| users.iter().any(|user| *user != 0))
}

/// Asks whether the phone takes `adb` connections over the network: Android 11 and later have a
/// setting for it, and `adb tcpip` sets a port on any version.
const ADB_WIRELESS: &str =
    "echo wifi=$(settings get global adb_wifi_enabled); echo port=$(getprop service.adb.tcp.port)";

/// The answer to [`ADB_WIRELESS`]; None when it is not one.
fn adb_wireless(answer: &str) -> Option<bool> {
    let field = |name: &str| {
        answer
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    let setting = match field("wifi=")? {
        "1" => true,
        "0" | "null" => false,
        _ => return None,
    };
    let port = field("port=")?.parse::<i32>().is_ok_and(|port| port > 0);
    Some(setting || port)
}

// MARK: The real probe

/// Runs `xcrun devicectl` and `adb`. Used by `tether lab` and by a host with `--lab-devices`;
/// never by tests.
pub struct SystemProbe {
    xcrun: PathBuf,
    adb: Option<PathBuf>,
}

impl SystemProbe {
    pub fn new() -> Self {
        Self {
            xcrun: "xcrun".into(),
            adb: find_adb(),
        }
    }

    /// `devicectl … --json-output <file>`: devicectl writes its JSON to a file, which is read
    /// and removed.
    async fn devicectl(&self, args: &[&str]) -> Result<Value, String> {
        devicectl(&self.xcrun, args).await
    }

    /// `adb shell` on `phone` alone.
    async fn adb_shell(&self, phone: &Attached, words: &[&str]) -> Result<String, String> {
        let adb = self.adb.as_ref().ok_or("tool_unavailable")?;
        let mut args = vec!["-s", phone.id.as_str(), "shell"];
        args.extend_from_slice(words);
        run(adb, &args).await
    }

    /// The iPhones and iPads in `scope`; None when devicectl did not answer.
    async fn iphones(&self, scope: Scope<'_>) -> Option<Vec<Attached>> {
        let listing = self.devicectl(&["list", "devices"]).await.ok()?;
        // Only phones in scope are asked their lock state, side by side: a phone nobody enrolled
        // gets no command of its own.
        let mut asking = JoinSet::new();
        for device in devicectl_devices(&listing, |_| None) {
            if scope.includes(&device.id)
                && !device.virtual_device
                && device.condition == Condition::Unknown
            {
                let xcrun = self.xcrun.clone();
                asking.spawn(async move {
                    let args = ["device", "info", "lockState", "--device", &device.id];
                    let state = devicectl(&xcrun, &args).await;
                    let locked = state.ok().as_ref().and_then(devicectl_locked);
                    (device.id, locked)
                });
            }
        }
        let mut locks = HashMap::new();
        while let Some(answer) = asking.join_next().await {
            if let Ok((id, locked)) = answer {
                locks.insert(id, locked);
            }
        }
        let mut phones = devicectl_devices(&listing, |id| locks.get(id).copied().flatten());
        phones.retain(|device| scope.includes(&device.id));
        Some(phones)
    }

    /// The Android phones in `scope`; None when adb is missing or did not answer.
    async fn androids(&self, scope: Scope<'_>) -> Option<Vec<Attached>> {
        let adb = self.adb.as_ref()?;
        let listing = run(adb, &["devices", "-l"]).await.ok()?;
        let mut asking = JoinSet::new();
        for (index, (serial, state)) in adb_serials(&listing).into_iter().enumerate() {
            if !scope.includes(&serial) {
                continue;
            }
            let adb = adb.clone();
            asking.spawn(async move {
                let probe = if state == "device" {
                    run(&adb, &["-s", &serial, "shell", ADB_PROBE]).await.ok()
                } else {
                    None
                };
                (index, adb_device(&serial, &state, probe.as_deref()))
            });
        }
        let mut phones = Vec::new();
        while let Some(answer) = asking.join_next().await {
            phones.extend(answer.ok());
        }
        phones.sort_by_key(|(index, _)| *index);
        Some(phones.into_iter().map(|(_, phone)| phone).collect())
    }
}

impl Default for SystemProbe {
    fn default() -> Self {
        Self::new()
    }
}

fn find_adb() -> Option<PathBuf> {
    // The one the Mac's owner names (`tether serve --adb`), and then no other.
    if let Some(named) = std::env::var_os("TETHER_SERVE_ADB").filter(|path| !path.is_empty()) {
        return Some(PathBuf::from(named)).filter(|path| path.is_file());
    }
    let mut candidates = Vec::new();
    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(root) = std::env::var_os(key) {
            candidates.push(PathBuf::from(root).join("platform-tools/adb"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join("Library/Android/sdk/platform-tools/adb"));
    }
    candidates.push("/opt/homebrew/bin/adb".into());
    candidates.push("/usr/local/bin/adb".into());
    candidates.into_iter().find(|path| path.is_file())
}

async fn run(program: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(TIMEOUT, command.output())
        .await
        .map_err(|_| "timed_out".to_owned())?
        .map_err(|_| "tool_unavailable".to_owned())?;
    if !output.status.success() || output.stdout.len() > MAX_OUTPUT {
        return Err("tool_failed".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn devicectl(xcrun: &Path, args: &[&str]) -> Result<Value, String> {
    let dir = std::env::temp_dir().join(format!("tether-lab-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).map_err(|_| "tool_failed".to_owned())?;
    let file = dir.join("out.json");
    let mut all = vec!["devicectl"];
    all.extend_from_slice(args);
    let path = file.to_string_lossy().into_owned();
    all.extend(["--quiet", "--json-output", &path]);
    let result = run(xcrun, &all).await;
    let data = std::fs::read(&file);
    let _ = std::fs::remove_dir_all(&dir);
    result?;
    let data = data.map_err(|_| "tool_failed".to_owned())?;
    serde_json::from_slice(&data).map_err(|_| "tool_failed".to_owned())
}

#[async_trait]
impl PhoneProbe for SystemProbe {
    async fn attached(&self, scope: Scope<'_>) -> Result<Sighting, String> {
        // Side by side, so that one tool that hangs does not hold up the other, and only the
        // tools the look needs.
        let (iphones, androids) = tokio::join!(
            async {
                match scope.asks(LabPlatform::Ios) {
                    true => self.iphones(scope).await,
                    false => None,
                }
            },
            async {
                match scope.asks(LabPlatform::Android) {
                    true => self.androids(scope).await,
                    false => None,
                }
            },
        );
        let mut sighting = Sighting::default();
        for (platform, phones) in [
            (LabPlatform::Ios, iphones),
            (LabPlatform::Android, androids),
        ] {
            if let Some(phones) = phones {
                sighting.answered.push(platform);
                sighting.phones.extend(phones);
            }
        }
        if sighting.answered.is_empty() {
            Err("tool_unavailable".into())
        } else {
            Ok(sighting)
        }
    }

    async fn apps(&self, phone: &Attached) -> Result<Vec<String>, String> {
        match phone.platform {
            LabPlatform::Ios => {
                let apps = self
                    .devicectl(&["device", "info", "apps", "--device", &phone.id])
                    .await?;
                if apps["result"]["apps"].is_array() {
                    devicectl_developer_apps(&apps)
                } else {
                    Err("tool_failed".into())
                }
            }
            LabPlatform::Android => {
                let adb = self.adb.as_ref().ok_or("tool_unavailable")?;
                let listing = run(
                    adb,
                    &["-s", &phone.id, "shell", "pm", "list", "packages", "-3"],
                )
                .await?;
                adb_user_packages(&listing)
            }
        }
    }

    async fn marks(&self, phone: &Attached) -> Result<Marks, String> {
        if phone.platform != LabPlatform::Android {
            return Ok(Marks::default());
        }
        let users = self.adb_shell(phone, &["pm", "list", "users"]).await?;
        if adb_other_users(&users).ok_or("tool_failed")? {
            // Enough to refuse or block the phone; the rest is not asked.
            return Ok(Marks {
                other_users: true,
                ..Marks::default()
            });
        }
        let wireless = self.adb_shell(phone, &[ADB_WIRELESS]).await?;
        let dump = self
            .adb_shell(phone, &["dumpsys", "package", "--checkin", "packages"])
            .await?;
        Ok(Marks {
            installed_at: adb_install_times(&dump).ok_or("tool_failed")?,
            wireless_debugging: adb_wireless(&wireless).ok_or("tool_failed")?,
            other_users: false,
        })
    }

    async fn uninstall(&self, phone: &Attached, app: &str) -> Result<(), String> {
        if !crate::tools::call::exact_app_id(app) {
            return Err("invalid_app".into());
        }
        match phone.platform {
            LabPlatform::Ios => self
                .devicectl(&["device", "uninstall", "app", "--device", &phone.id, app])
                .await
                .map(|_| ()),
            LabPlatform::Android => {
                let adb = self.adb.as_ref().ok_or("tool_unavailable")?;
                let out = run(adb, &["-s", &phone.id, "uninstall", app]).await?;
                if out.contains("Success") {
                    Ok(())
                } else {
                    Err("tool_failed".into())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `Packages/TetherPhysical`'s recorded `devicectl list devices`: one iPhone, paired, on the
    /// local network, with made-up IDs.
    const LIST: &str = include_str!(
        "../../../../../Packages/TetherPhysical/Tests/TetherPhysicalTests/Fixtures/list-devices.json"
    );
    const APPS: &str = include_str!(
        "../../../../../Packages/TetherPhysical/Tests/TetherPhysicalTests/Fixtures/apps.json"
    );
    const LOCK: &str = include_str!(
        "../../../../../Packages/TetherPhysical/Tests/TetherPhysicalTests/Fixtures/lockState.json"
    );

    #[test]
    fn reads_the_recorded_devicectl_listing() {
        let listing: Value = serde_json::from_str(LIST).unwrap();
        let lock: Value = serde_json::from_str(LOCK).unwrap();
        let phones = devicectl_devices(&listing, |_| devicectl_locked(&lock));
        let phone = phones
            .iter()
            .find(|phone| phone.id == "00000000-0000-0000-0000-00000000A001")
            .unwrap();
        assert_eq!(phone.platform, LabPlatform::Ios);
        assert_eq!(phone.form, Form::Phone);
        assert_eq!(phone.hardware.as_deref(), Some("00000000-000000000000A001"));
        assert_eq!(phone.model, "iPhone 18 Pro Max");
        assert_eq!(phone.connection, Connection::Network);
        // The recording was made with the phone locked.
        assert_eq!(phone.condition, Condition::Locked);
        assert!(!phone.virtual_device);
        // A real phone whose lock state is not known is never ready.
        let unknown = devicectl_devices(&listing, |_| None);
        assert!(
            unknown
                .iter()
                .filter(|phone| !phone.virtual_device)
                .all(|phone| phone.condition != Condition::Ready)
        );
        let open = devicectl_devices(&listing, |_| Some(false));
        assert!(open.iter().any(|phone| phone.condition == Condition::Ready));
    }

    fn iphone(changes: Value) -> Value {
        let mut device = json!({
            "identifier": "00000000-0000-0000-0000-00000000B001",
            "hardwareProperties": {"deviceType":"iPhone","marketingName":"iPhone 18","udid":"HW-B001","reality":"physical"},
            "deviceProperties": {"developerModeStatus":"enabled","osVersionNumber":"27.2"},
            "connectionProperties": {"pairingState":"paired","transportType":"wired"},
        });
        for (path, value) in changes.as_object().unwrap() {
            let (section, key) = path.split_once('.').unwrap();
            device[section][key] = value.clone();
        }
        json!({"result":{"devices":[device]}})
    }

    #[test]
    fn each_refusal_of_enrollment_can_be_seen_in_the_listing() {
        let read = |changes| devicectl_devices(&iphone(changes), |_| Some(false)).pop();
        assert_eq!(read(json!({})).unwrap().condition, Condition::Ready);
        assert_eq!(
            read(json!({"connectionProperties.pairingState":"unpaired"}))
                .unwrap()
                .condition,
            Condition::Untrusted
        );
        assert_eq!(
            read(json!({"deviceProperties.developerModeStatus":"disabled"}))
                .unwrap()
                .condition,
            Condition::DeveloperModeOff
        );
        assert!(
            read(json!({"hardwareProperties.reality":"simulated"}))
                .unwrap()
                .virtual_device
        );
        assert_eq!(
            read(json!({"hardwareProperties.deviceType":"iPad"}))
                .unwrap()
                .form,
            Form::Tablet
        );
        assert!(read(json!({"hardwareProperties.deviceType":"appleWatch"})).is_none());
        assert_eq!(
            devicectl_devices(&iphone(json!({})), |_| Some(true))[0].condition,
            Condition::Locked
        );
    }

    #[test]
    fn a_cleanup_sees_only_apps_developer_tools_installed() {
        let apps: Value = serde_json::from_str(APPS).unwrap();
        assert_eq!(
            devicectl_developer_apps(&apps).unwrap(),
            ["com.example.dev-app"]
        );
    }

    #[test]
    fn an_app_with_an_id_no_tool_takes_is_an_error_and_not_left_out() {
        let app = |id: Value, developer: bool| {
            json!({"result":{"apps":[
                {"bundleIdentifier":"com.example.a","builtByDeveloper":true,"removable":true},
                {"bundleIdentifier":id,"builtByDeveloper":developer,"removable":true},
            ]}})
        };
        for id in [json!("MyApp"), json!("--all"), Value::Null] {
            assert!(devicectl_developer_apps(&app(id.clone(), true)).is_err());
            // One the cleanup leaves alone anyway does not matter.
            assert_eq!(
                devicectl_developer_apps(&app(id, false)).unwrap(),
                ["com.example.a"]
            );
        }
        assert!(adb_user_packages("package:com.example.one\npackage:bad\n").is_err());
    }

    #[test]
    fn reads_first_install_times_of_each_android_format() {
        // Made-up packages in the lines Android 10, Android 12 and Android 16 print.
        let ten = "vers,1\n\
            pkg,com.example.a,10101,12,1700000000001,1700000900000,com.android.vending\n\
            pkg-splt,base,0\n\
            pkg-usr,0,IbsusLiavpiha,0,?,\n\
            pkg,com.example.b,10102,3,1700000000002,1700000000002,?\n\
            pkg-usr,0,IbsusLiavpiha,0,?,\n\
            dis,com.example.a,10101,11,1230768000000,1230768000000,?\n\
            dis-usr,0,IbsusLiavpiha,0,?,\n";
        let twelve = ten.replace("com.android.vending", "com.android.vending(a,b)");
        let sixteen = "vers,1\n\
            pkg,com.example.a,10101,12,1700000900000,com.android.vending10123?,2\n\
            pkg-splt,base,0\n\
            pkg-splt,config.en,0\n\
            pkg-usr,0,IbsusLiavpiqha,0,?,1700000000001,\n\
            pkg,com.example.b,10102,3,1700000000002,?-1?,0\n\
            pkg-usr,0,IbsusLiavpiqha,0,com.android.shell,1700000000002,\n\
            dis,com.example.a,10101,11,1230768000000,?-1?,0\n\
            dis-usr,0,IbsusLiavpiqha,0,?,1230768000000,\n";
        for dump in [ten, &twelve, sixteen] {
            let times = adb_install_times(dump).unwrap();
            assert_eq!(times.len(), 2);
            assert_eq!(times["com.example.a"], 1_700_000_000_001);
            assert_eq!(times["com.example.b"], 1_700_000_000_002);
        }
        // An update changes the version and the other time only.
        let updated = sixteen.replace("10101,12,1700000900000", "10101,13,1800000000000");
        assert_eq!(adb_install_times(&updated), adb_install_times(sixteen));
        // A second line for a package, wherever it comes from, is not chosen between.
        for dump in [ten, sixteen] {
            assert!(adb_install_times(&format!("{dump}pkg,com.example.a,1,1,5,6,?\n")).is_none());
        }
        assert!(
            adb_install_times(&sixteen.replacen("pkg-splt,base,0", "pkg-usr,0,I,0,?,5,", 1))
                .is_none()
        );
        // A dump that was cut short names no time for the last package.
        let cut = &sixteen[..sixteen.find("1700000000001").unwrap() + 6];
        assert!(
            !adb_install_times(cut)
                .unwrap()
                .contains_key("com.example.a")
        );
    }

    #[test]
    fn reads_the_users_and_wireless_debugging_of_an_android_phone() {
        let one = "Users:\n\tUserInfo{0:Owner:c13} running\n";
        assert_eq!(adb_other_users(one), Some(false));
        let work = format!("{one}\tUserInfo{{10:Work profile:1030}} running\n");
        assert_eq!(adb_other_users(&work), Some(true));
        for text in ["", "Error: no access", "\tUserInfo{x:Owner:c13}"] {
            assert_eq!(adb_other_users(text), None);
        }
        for (answer, on) in [
            ("wifi=0\nport=\n", Some(false)),
            ("wifi=null\nport=-1\n", Some(false)),
            ("wifi=1\nport=\n", Some(true)),
            ("wifi=0\nport=5555\n", Some(true)),
            ("wifi=\nport=\n", None),
            ("", None),
        ] {
            assert_eq!(adb_wireless(answer), on, "{answer}");
        }
    }

    #[test]
    fn reads_adb_listings_and_properties() {
        let listing = "List of devices attached\n\
            R5CT00000A device usb:1-1 product:x model:Test_Phone device:x transport_id:1\n\
            emulator-5554 device product:sdk model:sdk transport_id:2\n\
            R5CT00000B unauthorized usb:1-2 transport_id:3\n\
            192.0.2.4:5555 device product:x model:x transport_id:4\n";
        let serials = adb_serials(listing);
        assert_eq!(serials.len(), 4);
        let probe = "mfr=Example\nmodel=Test Phone\nrel=15\nabi=arm64-v8a,armeabi-v7a\nser=R5CT00000A\nchar=phone\nqemu=\nlock=0\n";
        let phone = adb_device("R5CT00000A", "device", Some(probe));
        assert_eq!(phone.model, "Example Test Phone");
        assert_eq!(phone.os, "15");
        assert_eq!(phone.abis, ["arm64-v8a", "armeabi-v7a"]);
        assert!(adb_device("X", "device", Some("rel=15\n")).abis.is_empty());
        assert_eq!(phone.condition, Condition::Ready);
        assert_eq!(phone.hardware.as_deref(), Some("R5CT00000A"));
        assert_eq!(phone.connection, Connection::Usb);
        assert!(adb_device("emulator-5554", "device", Some(probe)).virtual_device);
        assert!(adb_device("X", "device", Some("qemu=1\n")).virtual_device);
        // An emulator reached at a network address, as `adb connect` makes one.
        for props in [
            "bqemu=1\n",
            "hw=ranchu\n",
            "hw=goldfish\n",
            "char=emulator\n",
            "char=nosdcard,emulator\n",
        ] {
            let seen = adb_device("127.0.0.1:5555", "device", Some(props));
            assert!(seen.virtual_device, "{props}");
        }
        assert!(!adb_device("R5CT00000A", "device", Some("hw=qcom\nchar=phone\n")).virtual_device);
        assert_eq!(
            adb_device("R5CT00000B", "unauthorized", None).condition,
            Condition::DebuggingNotAllowed
        );
        // Not asked, so not known: never mistaken for another phone.
        assert!(
            adb_device("R5CT00000B", "unauthorized", None)
                .hardware
                .is_none()
        );
        assert_eq!(
            adb_device("R5CT00000A", "device", Some("lock=1\nser=R5CT00000A\n")).condition,
            Condition::Locked
        );
        let network = adb_device("192.0.2.4:5555", "device", Some("ser=R5CT00000C\nrel=14\n"));
        assert_eq!(network.connection, Connection::Network);
        assert_eq!(network.address.as_deref(), Some("192.0.2.4:5555"));
        assert_eq!(network.hardware.as_deref(), Some("R5CT00000C"));
        // A network phone that does not give its serial has no hardware identity.
        assert!(
            adb_device("192.0.2.4:5555", "device", Some("rel=14\n"))
                .hardware
                .is_none()
        );
        assert_eq!(
            adb_user_packages("package:com.example.one\n\npackage:com.example.two\n").unwrap(),
            ["com.example.one", "com.example.two"]
        );
    }

    /// Stand-ins for `xcrun` and `adb` that write down how they were called.
    #[cfg(target_os = "macos")]
    mod tools {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// With `meet`, each tool's listing waits for the other tool to start, and fails when it
        /// does not within ten seconds.
        fn probe(dir: &Path, meet: bool) -> SystemProbe {
            std::fs::write(dir.join("list.json"), LIST).unwrap();
            std::fs::write(dir.join("lock.json"), LOCK).unwrap();
            let folder = dir.display();
            let script = |name: &str, other: &str, body: &str| {
                let wait = if meet {
                    format!(
                        "n=0; while [ ! -e '{folder}/{other}' ]; do n=$((n+1)); [ $n -gt 200 ] && exit 1; sleep 0.05; done"
                    )
                } else {
                    String::new()
                };
                let path = dir.join(format!("{name}.sh"));
                let text = format!("#!/bin/sh\necho \"$@\" >> '{folder}/{name}'\n{wait}\n{body}\n");
                std::fs::write(&path, text).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
                path
            };
            SystemProbe {
                xcrun: script(
                    "xcrun",
                    "adb",
                    &format!(
                        "for out in \"$@\"; do :; done\ncase \"$*\" in *lockState*) cat '{folder}/lock.json' ;; *) cat '{folder}/list.json' ;; esac > \"$out\""
                    ),
                ),
                adb: Some(script(
                    "adb",
                    "xcrun",
                    "case \"$*\" in devices*) echo 'List of devices attached'; echo 'SERIAL-A device usb:1-1'; echo 'SERIAL-B device usb:1-2' ;; \
                     *'list users') echo 'UserInfo{0:Owner:c13} running'; [ \"$2\" = SERIAL-B ] && echo 'UserInfo{10:Work:1030}' ;; \
                     *adb_wifi_enabled*) echo wifi=1; echo port= ;; \
                     *--checkin*) echo pkg,com.example.a,10101,1,7,8,? ;; \
                     *) echo \"ser=$2\"; echo rel=15; echo lock=0 ;; esac; true",
                )),
            }
        }

        fn calls(dir: &Path, tool: &str) -> String {
            std::fs::read_to_string(dir.join(tool)).unwrap_or_default()
        }

        #[tokio::test]
        async fn a_look_runs_only_the_tools_of_its_phones_and_asks_only_them() {
            const IPHONE: &str = "00000000-0000-0000-0000-00000000A001";
            let dir = tempfile::tempdir().unwrap();
            let probe = probe(dir.path(), false);
            let ios = [(LabPlatform::Ios, IPHONE.to_owned())];
            let seen = probe.attached(Scope::Only(&ios)).await.unwrap();
            assert_eq!(seen.answered, [LabPlatform::Ios]);
            assert_eq!(seen.phones.len(), 1);
            assert_eq!(seen.phones[0].condition, Condition::Locked);
            assert_eq!(calls(dir.path(), "adb"), "");
            let asked = calls(dir.path(), "xcrun");
            assert!(asked.lines().skip(1).all(|line| line.contains(IPHONE)));
            std::fs::remove_file(dir.path().join("xcrun")).unwrap();
            let android = [(LabPlatform::Android, "SERIAL-A".to_owned())];
            let seen = probe.attached(Scope::Only(&android)).await.unwrap();
            assert_eq!(seen.answered, [LabPlatform::Android]);
            assert_eq!(seen.phones[0].condition, Condition::Ready);
            assert_eq!(calls(dir.path(), "xcrun"), "");
            assert!(!calls(dir.path(), "adb").contains("SERIAL-B"));
            // Enrolling asks both tools for their lists and nothing of any other phone.
            let seen = probe.attached(Scope::Id("SERIAL-A")).await.unwrap();
            assert_eq!(seen.phones.len(), 1);
            assert!(!calls(dir.path(), "adb").contains("SERIAL-B"));
            assert!(!calls(dir.path(), "xcrun").contains("lockState"));
        }

        #[tokio::test]
        async fn the_marks_of_an_android_phone_come_from_three_questions() {
            let dir = tempfile::tempdir().unwrap();
            let probe = probe(dir.path(), false);
            let seen = probe.attached(Scope::Id("SERIAL-A")).await.unwrap();
            let marks = probe.marks(&seen.phones[0]).await.unwrap();
            assert_eq!(marks.installed_at["com.example.a"], 7);
            assert!(marks.wireless_debugging && !marks.other_users);
            // A phone with a second user is refused whatever else it says.
            let seen = probe.attached(Scope::Id("SERIAL-B")).await.unwrap();
            assert!(probe.marks(&seen.phones[0]).await.unwrap().other_users);
            assert!(!calls(dir.path(), "adb").contains("SERIAL-B shell dumpsys package"));
        }

        #[tokio::test]
        async fn the_two_tools_run_side_by_side() {
            let dir = tempfile::tempdir().unwrap();
            let seen = probe(dir.path(), true).attached(Scope::All).await.unwrap();
            assert_eq!(seen.answered, [LabPlatform::Ios, LabPlatform::Android]);
        }
    }
}
