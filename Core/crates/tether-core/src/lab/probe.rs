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
    // Count before filtering. Discarding a contradictory row must not make a second phone
    // with the same CoreDevice ID safe to query. As in device_info, case does not matter.
    let mut counts = HashMap::new();
    for id in devices.iter().filter_map(|d| d["identifier"].as_str()) {
        *counts.entry(id.to_ascii_lowercase()).or_insert(0) += 1;
    }
    devices
        .iter()
        .filter_map(|device| {
            let id = device_token(&device["identifier"])?;
            if counts.get(&id.to_ascii_lowercase()) != Some(&1) {
                return None;
            }
            devicectl_device(device, id, &lock)
        })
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

fn device_token(value: &Value) -> Option<&str> {
    value.as_str().filter(|token| {
        !token.is_empty() && !token.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

/// Xcode can supply the same field under `properties` and in the legacy dictionaries.
/// A missing field is allowed (e.g. an unpaired device with no UDID). A malformed or
/// contradictory value in either copy makes the whole row unsafe to use.
fn device_field<'a>(sections: [&'a Value; 2], key: &str) -> Result<Option<&'a str>, ()> {
    let mut found = None;
    for section in sections {
        if section.is_null() {
            continue;
        }
        let Some(value) = section.as_object().ok_or(())?.get(key) else {
            continue;
        };
        let token = device_token(value).ok_or(())?;
        if found.is_some_and(|previous| previous != token) {
            return Err(());
        }
        found = Some(token);
    }
    Ok(found)
}

/// Older tools may omit Developer Mode. Every status that is present must
/// say enabled. Only the newer state dictionary also accepts a tagged value.
fn developer_enabled(device: &Value) -> bool {
    let legacy = &device["deviceProperties"];
    let state = &device["properties"]["state"];
    if [legacy, state]
        .iter()
        .any(|section| !section.is_null() && !section.is_object())
    {
        return false;
    }
    legacy
        .get("developerModeStatus")
        .is_none_or(|status| status == "enabled")
        && state.get("developerModeStatus").is_none_or(|status| {
            status == "enabled"
                || (status.as_object().is_some_and(|tags| tags.len() == 1)
                    && status["enabled"].is_object()
                    && status["enabled"].get("mode").is_none_or(Value::is_u64))
        })
}

fn devicectl_device(
    device: &Value,
    id: &str,
    lock: &impl Fn(&str) -> Option<bool>,
) -> Option<Attached> {
    let hardware_fields = [
        &device["properties"]["hardware"],
        &device["hardwareProperties"],
    ];
    let connection_fields = [
        &device["properties"]["connection"],
        &device["connectionProperties"],
    ];
    let kind = device_field(hardware_fields, "deviceType").ok()??;
    let form = match kind.to_ascii_lowercase().as_str() {
        "iphone" | "ipod" => Form::Phone,
        "ipad" => Form::Tablet,
        _ => return None,
    };
    let simulated = match device_field(hardware_fields, "reality").ok()? {
        Some("simulated") => true,
        Some("physical") | None => false,
        _ => return None,
    };
    let virtual_device = simulated
        || device["visibilityClass"] == "simulators"
        || device["properties"]["state"]["visibilityClass"] == "simulators";
    let hardware = device_field(hardware_fields, "udid")
        .ok()?
        .map(str::to_owned);
    let transport = device_field(connection_fields, "transportType").ok()?;
    let pairing = device_field(connection_fields, "pairingState").ok()?;
    let connection_state = text(device, &[&["properties", "connection", "state"]]);
    // A paired phone that is not here now is not attached.
    if !virtual_device && connection_state == Some("unavailable") {
        return None;
    }
    // Automatic enrollment needs evidence of a cable. Keep simulators for the explicit refusal.
    let connection = match transport {
        Some("wired") => Connection::Usb,
        Some("localNetwork") => Connection::Network,
        _ if virtual_device => Connection::Usb,
        _ => return None,
    };
    let condition = if pairing.is_some_and(|pairing| pairing != "paired") {
        Condition::Untrusted
    } else if !developer_enabled(device) {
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
/// A partial list at enrollment could let cleanup remove a previously installed app.
/// Refuse ambiguous rows and developer apps without an ID usable for removal.
pub fn devicectl_developer_apps(apps: &Value) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for app in apps["result"]["apps"].as_array().ok_or("tool_failed")? {
        if app["builtByDeveloper"] == false || app["removable"] == false {
            continue;
        }
        if app["builtByDeveloper"] != true
            || app.get("removable").is_some_and(|flag| !flag.is_boolean())
        {
            return Err("tool_failed".into());
        }
        found.push(removable(
            app["bundleIdentifier"].as_str().unwrap_or_default(),
        )?);
    }
    Ok(found)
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
/// Keep the window dump on the phone. Only a successful report with explicit false flags
/// and no diagnostics proves the phone is unlocked. A single true flag takes precedence.
pub const ADB_PROBE: &str = r#"echo mfr=$(getprop ro.product.manufacturer)
echo model=$(getprop ro.product.model)
echo rel=$(getprop ro.build.version.release)
echo abi=$(getprop ro.product.cpu.abilist)
echo ser=$(getprop ro.serialno)
echo char=$(getprop ro.build.characteristics)
echo qemu=$(getprop ro.kernel.qemu)
echo bqemu=$(getprop ro.boot.qemu)
echo hw=$(getprop ro.hardware)
lock=unknown
if window=$(dumpsys window 2>&1); then
    flag='(^|[[:space:]])(mDreamingLockscreen|mShowingLockscreen|mKeyguardShowing|isKeyguardShowing)=[^[:space:]]*'
    error='permission deni(al|ed)|securityexception|dump timeout|error dumping|failed to dump'
    if fields=$(printf '%s\n' "$window" | grep -Eio "$flag|$error") && [ -n "$fields" ]; then
        set -f
        lock=0
        for field in $fields; do
            case "${field#*=}" in
                true) lock=1; break ;;
                false) ;;
                *) lock=unknown ;;
            esac
        done
    fi
fi
echo lock=$lock"#;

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
        "device" => match field("lock").parse::<u32>() {
            Ok(0) => Condition::Ready,
            Ok(_) => Condition::Locked,
            Err(_) => Condition::Unknown,
        },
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
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| removable(line.strip_prefix("package:").ok_or("tool_failed")?))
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
    let mut users = HashSet::new();
    for line in listing.lines().map(str::trim) {
        if line.is_empty() || line == "Users:" {
            continue;
        }
        // Only a complete list can establish that there is no work profile.
        let (info, suffix) = line.strip_prefix("UserInfo{")?.split_once('}')?;
        let (id, fields) = info.split_once(':')?;
        let (_, flags) = fields.rsplit_once(':')?;
        if flags.is_empty()
            || !flags.bytes().all(|c| c.is_ascii_hexdigit())
            || suffix.contains("UserInfo")
            || !users.insert(id.parse::<u32>().ok()?)
        {
            return None;
        }
    }
    users.contains(&0).then_some(users.len() > 1)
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
            if scope.includes_phone(device.platform, &device.id)
                && !device.virtual_device
                && device.condition == Condition::Unknown
            {
                let xcrun = self.xcrun.clone();
                asking.spawn(async move {
                    let state = device_info(&xcrun, "lockState", &device.id).await;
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
        phones.retain(|device| scope.includes_phone(device.platform, &device.id));
        Some(phones)
    }

    /// The Android phones in `scope`; None when adb is missing or did not answer.
    async fn androids(&self, scope: Scope<'_>) -> Option<Vec<Attached>> {
        let adb = self.adb.as_ref()?;
        let listing = run(adb, &["devices", "-l"]).await.ok()?;
        let mut asking = JoinSet::new();
        for (index, (serial, state)) in adb_serials(&listing).into_iter().enumerate() {
            if !scope.includes_phone(LabPlatform::Android, &serial) {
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

/// Older tools omit the CoreDevice identifier. When present it must name the
/// requested phone before its lock state or app inventory can be trusted.
async fn device_info(xcrun: &Path, question: &str, id: &str) -> Result<Value, String> {
    let reply = devicectl(xcrun, &["device", "info", question, "--device", id]).await?;
    if let Some(reported) = reply["result"].get("deviceIdentifier")
        && !reported
            .as_str()
            .is_some_and(|value| !value.trim().is_empty() && value.eq_ignore_ascii_case(id))
    {
        return Err("tool_failed".into());
    }
    Ok(reply)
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
                let apps = device_info(&self.xcrun, "apps", &phone.id).await?;
                devicectl_developer_apps(&apps)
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

    async fn other_users(&self, phone: &Attached) -> Result<bool, String> {
        let users = self.adb_shell(phone, &["pm", "list", "users"]).await?;
        adb_other_users(&users).ok_or_else(|| "tool_failed".into())
    }

    async fn marks(&self, phone: &Attached) -> Result<Marks, String> {
        if phone.platform != LabPlatform::Android {
            return Ok(Marks::default());
        }
        if self.other_users(phone).await? {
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
                // A new profile could appear after the last inventory. Never
                // let adb use its default of uninstalling for all users.
                let out = run(adb, &["-s", &phone.id, "uninstall", "--user", "0", app]).await?;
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
    fn automatic_enrollment_needs_a_confirmed_wired_iphone() {
        use crate::lab::{enroll::automatic_candidates, store::LabFile};

        let file = LabFile::default();
        for transport in ["wired", "localNetwork", "unknown", "sameMachine", ""] {
            let mut listing = iphone(json!({"connectionProperties.transportType":transport}));
            for nested in [false, true] {
                if nested {
                    let device = &mut listing["result"]["devices"][0];
                    device["properties"] = json!({"connection":device["connectionProperties"]});
                    device["connectionProperties"] = Value::Null;
                }
                let phones = devicectl_devices(&listing, |_| Some(false));
                let candidates = automatic_candidates(&file, &phones);
                match transport {
                    "wired" => assert_eq!(candidates.len(), 1),
                    "localNetwork" => {
                        assert!(candidates.is_empty());
                        assert_eq!(phones[0].connection, Connection::Network);
                    }
                    _ => assert!(phones.is_empty(), "{transport}"),
                }
            }
        }
    }

    fn wired_iphone_with_both_shapes() -> Value {
        let mut listing: Value = serde_json::from_str(LIST).unwrap();
        let mut device = listing["result"]["devices"][0].take();
        device["properties"]["connection"]["transportType"] = json!("wired");
        device["connectionProperties"]["transportType"] = json!("wired");
        device
    }

    #[test]
    fn devicectl_accepts_either_shape_or_agreeing_identity_and_transport() {
        use crate::lab::{enroll::automatic_candidates, store::LabFile};

        for omit in [
            &[][..],
            &["properties"],
            &["hardwareProperties", "connectionProperties"],
        ] {
            let mut phone = wired_iphone_with_both_shapes();
            for &key in omit {
                phone.as_object_mut().unwrap().remove(key);
            }
            let listing = json!({"result":{"devices":[phone]}});
            let phones = devicectl_devices(&listing, |_| Some(false));
            let candidates = automatic_candidates(&LabFile::default(), &phones);
            assert_eq!(candidates.len(), 1);
            assert_eq!(
                candidates[0].hardware.as_deref(),
                Some("00000000-000000000000A001")
            );
        }
    }

    #[test]
    fn devicectl_refuses_conflicting_or_malformed_identity_and_transport() {
        for (section, field, conflict) in [
            ("connection", "transportType", "localNetwork"),
            ("connection", "pairingState", "unpaired"),
            ("hardware", "udid", "00000000-000000000000A002"),
            ("hardware", "reality", "simulated"),
            ("hardware", "deviceType", "iPad"),
        ] {
            for nested in [false, true] {
                for bad in [
                    json!(conflict),
                    Value::Null,
                    json!(7),
                    json!(""),
                    json!(" "),
                ] {
                    let mut phone = wired_iphone_with_both_shapes();
                    if nested {
                        phone["properties"][section][field] = bad;
                    } else {
                        phone[format!("{section}Properties")][field] = bad;
                    }
                    let listing = json!({"result":{"devices":[phone]}});
                    assert!(
                        devicectl_devices(&listing, |_| Some(false)).is_empty(),
                        "{field}"
                    );
                }
            }
        }
    }

    #[test]
    fn devicectl_refuses_malformed_identity_without_a_second_copy() {
        for udid in [Value::Null, json!(7), json!(""), json!("HW B001")] {
            let listing = iphone(json!({"hardwareProperties.udid":udid}));
            assert!(devicectl_devices(&listing, |_| Some(false)).is_empty());
        }
    }

    #[test]
    fn devicectl_rejecting_a_conflict_cannot_make_a_duplicate_id_usable() {
        let phone = wired_iphone_with_both_shapes();
        let mut other = phone.clone();
        other["hardwareProperties"]["udid"] = json!("00000000-000000000000A002");
        let separate = iphone(json!({}))["result"]["devices"][0].take();
        let listing = json!({"result":{"devices":[phone, other, separate]}});
        let phones = devicectl_devices(&listing, |_| Some(false));
        assert_eq!(phones.len(), 1);
        assert_eq!(phones[0].hardware.as_deref(), Some("HW-B001"));
    }

    #[test]
    fn devicectl_checks_both_developer_mode_reports_before_automatic_enrollment() {
        use crate::lab::{enroll::automatic_candidates, store::LabFile};

        for nested in [false, true] {
            for status in [
                json!("disabled"),
                json!({"disabled": {}}),
                json!({"enabled": {}, "unavailable": {}}),
                json!({"enabled": false}),
                json!({}),
                json!(7),
                Value::Null,
            ] {
                // Leave the other copy enabled, just as in Xcode's recording.
                let mut phone = wired_iphone_with_both_shapes();
                if nested {
                    phone["properties"]["state"]["developerModeStatus"] = status;
                } else {
                    phone["deviceProperties"]["developerModeStatus"] = status;
                }
                let listing = json!({"result":{"devices":[phone]}});
                let phones = devicectl_devices(&listing, |_| Some(false));
                assert_eq!(phones[0].condition, Condition::DeveloperModeOff);
                assert!(automatic_candidates(&LabFile::default(), &phones).is_empty());
            }
        }
    }

    #[test]
    fn devicectl_accepts_developer_mode_as_text_or_a_tag_and_keeps_legacy_devices() {
        use crate::lab::{enroll::automatic_candidates, store::LabFile};

        let mut phone = wired_iphone_with_both_shapes();
        phone["deviceProperties"]
            .as_object_mut()
            .unwrap()
            .remove("developerModeStatus");
        for status in [
            Some(json!({"enabled":{"mode":1}})),
            Some(json!("enabled")),
            None,
        ] {
            let state = phone["properties"]["state"].as_object_mut().unwrap();
            if let Some(status) = status {
                state.insert("developerModeStatus".into(), status);
            } else {
                state.remove("developerModeStatus");
            }
            let listing = json!({"result":{"devices":[phone]}});
            let phones = devicectl_devices(&listing, |_| Some(false));
            assert_eq!(automatic_candidates(&LabFile::default(), &phones).len(), 1);
        }

        // A simulator is still identifiable for an explicit enrollment refusal.
        let listing = iphone(json!({
            "hardwareProperties.reality":"simulated",
            "deviceProperties.developerModeStatus":"disabled"
        }));
        let phones = devicectl_devices(&listing, |_| None);
        assert!(phones[0].virtual_device);
        assert!(automatic_candidates(&LabFile::default(), &phones).is_empty());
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
    fn incomplete_ios_app_inventory_never_becomes_an_empty_or_partial_kept_list() {
        let app = json!({"bundleIdentifier":"com.example.kept","builtByDeveloper":true});
        let listing = |row: Value| json!({"result":{"apps":[app, row]}});
        for row in [
            Value::Null,
            json!({}),
            json!({"bundleIdentifier":"com.example.another","removable":true}),
            json!({"bundleIdentifier":"com.example.another","builtByDeveloper":"true"}),
            json!({"bundleIdentifier":"com.example.another","builtByDeveloper":true,"removable":"false"}),
        ] {
            assert_eq!(
                devicectl_developer_apps(&listing(row)),
                Err("tool_failed".into())
            );
        }
        assert!(devicectl_developer_apps(&json!({"result":{}})).is_err());
        assert!(
            devicectl_developer_apps(&json!({"result":{"apps":[]}}))
                .unwrap()
                .is_empty()
        );
        // A definite exclusion needs no uninstallable ID. Older tools may omit
        // the removable flag on an explicitly identified developer app.
        for excluded in [
            json!({"removable":false}),
            json!({"builtByDeveloper":false}),
        ] {
            assert_eq!(
                devicectl_developer_apps(&listing(excluded)).unwrap(),
                ["com.example.kept"]
            );
        }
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
    fn an_unreadable_android_package_list_is_not_an_empty_or_partial_inventory() {
        assert!(adb_user_packages(" \r\n").unwrap().is_empty());
        assert_eq!(
            adb_user_packages("package:com.example.Kept\r\n").unwrap(),
            ["com.example.Kept"]
        );
        for text in [
            "unexpected output",
            "package:com.example.one\npackage com.example.kept\n",
        ] {
            assert!(adb_user_packages(text).is_err());
        }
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
        for incomplete in [
            "UserInfo{0:Owner",
            "UserInfo{",
            "unreadable",
            "UserInfo{0:Second:10}",
        ] {
            assert_eq!(adb_other_users(&format!("{one}{incomplete}\n")), None);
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
    fn a_partial_android_probe_cannot_confirm_an_unlocked_phone() {
        for lock in ["", "lock=", "lock=unknown", "lock=-1"] {
            let reply = format!("ser=SERIAL-A\nrel=15\n{lock}\n");
            let seen = adb_device("SERIAL-A", "device", Some(&reply));
            assert_eq!(seen.condition, Condition::Unknown, "{lock}");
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

    #[cfg(unix)]
    #[test]
    fn android_lock_probe_requires_explicit_unlock_evidence() {
        // Exercise the script itself. A missing field in its input must not become lock=0.
        let script = format!(
            r#"getprop() {{ :; }}
dumpsys() {{ printf '%s\n' "$WINDOW"; return "$STATUS"; }}
{ADB_PROBE}"#
        );
        let condition = |window: &str, status: i32| {
            let output = std::process::Command::new("/bin/sh")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("WINDOW", window)
                .env("STATUS", status.to_string())
                .args(["-c", &script])
                .output()
                .unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            adb_device(
                "SERIAL-A",
                "device",
                output.status.success().then_some(text.as_str()),
            )
            .condition
        };
        for field in [
            "mDreamingLockscreen",
            "mShowingLockscreen",
            "isKeyguardShowing",
            "mKeyguardShowing",
        ] {
            assert_eq!(
                condition(&format!("  {field}=false other=true"), 0),
                Condition::Ready
            );
            assert_eq!(condition(&format!("  {field}=true"), 0), Condition::Locked);
        }
        assert_eq!(
            condition("mShowingLockscreen=false\nisKeyguardShowing=false", 0),
            Condition::Ready
        );
        for window in [
            "mShowingLockscreen=false isKeyguardShowing=true",
            "mShowingLockscreen=false mKeyguardShowing=true",
            "mDreamingLockscreen=true\nmShowingLockscreen=false",
        ] {
            assert_eq!(condition(window, 0), Condition::Locked, "{window}");
        }
        for window in [
            "",
            "an unfamiliar window report",
            "mShowingLockscreen=unknown",
            "mShowingLockscreen=unknown isKeyguardShowing=false",
            "mShowingLockscreen=false mKeyguardShowing=unknown",
            "notisKeyguardShowing=false",
            "isKeyguardShowing=falsehood",
            "Permission Denial: can't dump window",
            "isKeyguardShowing=false\nPermission Denial: can't dump window",
            "isKeyguardShowing=false\nDUMP TIMEOUT EXPIRED",
        ] {
            assert_eq!(condition(window, 0), Condition::Unknown, "{window}");
        }
        assert_eq!(condition("isKeyguardShowing=false", 1), Condition::Unknown);
    }

    /// Stand-ins for `xcrun` and `adb` that write down how they were called.
    #[cfg(unix)]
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
                        "for out in \"$@\"; do :; done\ncase \"$4\" in lockState) cat '{folder}/lock.json' ;; apps) cat '{folder}/apps.json' ;; *) cat '{folder}/list.json' ;; esac > \"$out\""
                    ),
                ),
                adb: Some(script(
                    "adb",
                    "xcrun",
                    "case \"$*\" in devices*) echo 'List of devices attached'; echo 'SERIAL-A device usb:1-1'; echo 'SERIAL-B device usb:1-2' ;; \
                     *'uninstall --user 0 com.example.job') echo Success ;; \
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
        async fn devicectl_lock_and_apps_must_belong_to_the_requested_phone() {
            let dir = tempfile::tempdir().unwrap();
            let probe = probe(dir.path(), false);
            let listing = iphone(json!({}));
            let id = listing["result"]["devices"][0]["identifier"]
                .as_str()
                .unwrap();
            std::fs::write(dir.path().join("list.json"), listing.to_string()).unwrap();
            let ios = [(LabPlatform::Ios, id.to_owned())];
            for (reported, same) in [
                (Some(json!(id)), true),
                (Some(json!(id.to_ascii_lowercase())), true),
                (None, true), // Older tools omit the identifier.
                (Some(json!("00000000-0000-0000-0000-00000000A001")), false),
                (Some(Value::Null), false),
                (Some(json!(42)), false),
                (Some(json!("")), false),
            ] {
                let mut lock: Value = serde_json::from_str(LOCK).unwrap();
                let mut apps: Value = serde_json::from_str(APPS).unwrap();
                lock["result"]["passcodeRequired"] = json!(false);
                for reply in [&mut lock, &mut apps] {
                    if let Some(value) = &reported {
                        reply["result"]["deviceIdentifier"] = value.clone();
                    } else {
                        reply["result"]
                            .as_object_mut()
                            .unwrap()
                            .remove("deviceIdentifier");
                    }
                }
                std::fs::write(dir.path().join("lock.json"), lock.to_string()).unwrap();
                std::fs::write(dir.path().join("apps.json"), apps.to_string()).unwrap();
                let seen = probe.attached(Scope::Only(&ios)).await.unwrap();
                let phone = &seen.phones[0];
                let expected = if same {
                    (Condition::Ready, Ok(vec!["com.example.dev-app".to_owned()]))
                } else {
                    (Condition::Unknown, Err("tool_failed".to_owned()))
                };
                assert_eq!(
                    (phone.condition, probe.apps(phone).await),
                    expected,
                    "{reported:?}"
                );
            }
            assert_eq!(calls(dir.path(), "adb"), "");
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
        async fn an_android_cleanup_only_uninstalls_for_the_first_user() {
            let dir = tempfile::tempdir().unwrap();
            let probe = probe(dir.path(), false);
            let seen = probe.attached(Scope::Id("SERIAL-A")).await.unwrap();
            probe
                .uninstall(&seen.phones[0], "com.example.job")
                .await
                .unwrap();
            let calls = calls(dir.path(), "adb");
            let removals: Vec<_> = calls
                .lines()
                .filter(|line| line.contains("uninstall"))
                .collect();
            assert_eq!(removals, ["-s SERIAL-A uninstall --user 0 com.example.job"]);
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
