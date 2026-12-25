//! Readers for what Android's tools print, free of I/O so they are tested from the Swift driver's
//! fixtures. Each one follows `AndroidParsing` in `Packages/TetherAndroid`.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tether_core::model::{AppInfo, AppLaunchOptions, HardwareButton, LogEntry, LogLevel};
use tether_core::orientation::DeviceOrientation;
use tether_core::settings::{
    Appearance, BatteryHealth, BatteryStatus, CellularState, Charger, ColorFilter, ContentSize,
    DeviceSetting, NetworkLatency, NetworkSpeed,
};

/// `key=value` lines (AVD and SDK `.ini` and `.properties` files).
pub fn properties(text: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            result.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    result
}

/// The `Physical`/`Override` value of a `wm size` or `wm density` report; the override wins, as
/// it is what the screen shows.
fn physical_or_override<T>(text: &str, label: &str, read: impl Fn(&str) -> Option<T>) -> Option<T> {
    let mut physical = None;
    let mut overridden = None;
    for line in text.lines() {
        for (kind, slot) in [("Physical", &mut physical), ("Override", &mut overridden)] {
            if let Some(at) = line.find(&format!("{kind} {label}:")) {
                let rest = line[at + kind.len() + label.len() + 2..].trim();
                if let Some(value) = read(rest.split_whitespace().next().unwrap_or("")) {
                    *slot = Some(value);
                }
            }
        }
    }
    overridden.or(physical)
}

/// `wm size`: "Physical size: 1080x2340", maybe followed by "Override size: …".
pub fn screen_size(text: &str) -> Option<(u32, u32)> {
    physical_or_override(text, "size", |value| {
        let (width, height) = value.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    })
}

/// `wm density`: "Physical density: 440", maybe "Override density: …".
pub fn density(text: &str) -> Option<u32> {
    physical_or_override(text, "density", |value| value.parse().ok())
}

/// Pixels per point: Android's density-independent pixel is 1/160 inch.
pub fn scale(density: u32) -> f64 {
    if density > 0 {
        f64::from(density) / 160.0
    } else {
        1.0
    }
}

/// `Surface.ROTATION_*` (0–3) as an orientation. ROTATION_90 is the device turned a quarter turn
/// counter-clockwise (its top edge to the left).
pub fn orientation(rotation: i64) -> DeviceOrientation {
    match rotation.rem_euclid(4) {
        1 => DeviceOrientation::LandscapeLeft,
        2 => DeviceOrientation::PortraitUpsideDown,
        3 => DeviceOrientation::LandscapeRight,
        _ => DeviceOrientation::Portrait,
    }
}

pub fn rotation(orientation: DeviceOrientation) -> u8 {
    match orientation {
        DeviceOrientation::Portrait => 0,
        DeviceOrientation::LandscapeLeft => 1,
        DeviceOrientation::PortraitUpsideDown => 2,
        DeviceOrientation::LandscapeRight => 3,
    }
}

/// The value after `key` up to the next character that cannot be part of a word.
fn word_after<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut search = text;
    while let Some(at) = search.find(key) {
        let before = search[..at].chars().last();
        let starts_word = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        let rest = &search[at + key.len()..];
        if starts_word {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            return Some(&rest[..end]);
        }
        search = rest;
    }
    None
}

/// What tells how the device is held, for [`display_rotation`]: the rotation of each display under
/// the line that names it.
pub const ROTATIONS: &str =
    "dumpsys window displays | grep -E 'Display: mDisplayId=|mCurrentRotation=|mRotation=[0-3]'";

/// The rotation of the device's own display in what [`ROTATIONS`] prints
/// ("mCurrentRotation=ROTATION_90", or "mRotation=1" from older releases). While a live screen
/// runs there is a second display, which never turns and may be listed first.
pub fn display_rotation(text: &str) -> Option<u8> {
    const DISPLAY: &str = "Display: mDisplayId=";
    let own = text
        .split(DISPLAY)
        .skip(1)
        .find(|part| part.split(|c: char| !c.is_ascii_digit()).next() == Some("0"));
    let text = own.unwrap_or(text);
    if let Some(value) = word_after(text, "mCurrentRotation=ROTATION_") {
        return match value {
            "0" => Some(0),
            "90" => Some(1),
            "180" => Some(2),
            "270" => Some(3),
            _ => None,
        };
    }
    match word_after(text, "mRotation=")? {
        value @ ("0" | "1" | "2" | "3") => value.parse().ok(),
        _ => None,
    }
}

/// `pm list packages -f --show-versioncode`:
/// "package:/data/app/…/base.apk=com.example versionCode:3". The path tells system apps (under
/// /system, /product, /vendor, /apex) from installed ones.
pub fn packages(text: &str) -> Vec<AppInfo> {
    let mut apps = Vec::new();
    for line in text.lines() {
        let Some(mut rest) = line.strip_prefix("package:") else {
            continue;
        };
        let mut version = None;
        if let Some(at) = rest.find(" versionCode:") {
            version = rest[at + " versionCode:".len()..]
                .split(' ')
                .next()
                .map(str::to_owned);
            rest = &rest[..at];
        }
        if let Some(at) = rest.find(" uid:") {
            rest = &rest[..at];
        }
        let (path, package) = match rest.rfind('=') {
            Some(at) => (Some(&rest[..at]), &rest[at + 1..]),
            None => (None, rest),
        };
        let is_system = path.is_some_and(|path| !path.starts_with("/data/"));
        apps.push(AppInfo {
            bundle_id: package.to_owned(),
            name: friendly_app_name(package),
            version,
            is_system_app: is_system,
            is_developer_app: !is_system,
            is_removable: !is_system,
            process_id: None,
        });
    }
    apps.sort_by(|a, b| a.bundle_id.cmp(&b.bundle_id));
    apps
}

fn is_package_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// The package of the resumed activity in `dumpsys activity activities`
/// ("mResumedActivity: ActivityRecord{… u0 com.example/.Main t12}") or of the focused window in
/// `dumpsys window` ("mCurrentFocus=Window{… u0 com.example/com.example.Main}").
pub fn foreground_package(text: &str) -> Option<String> {
    for key in [
        "mResumedActivity:",
        "ResumedActivity:",
        "mCurrentFocus=Window{",
        "mFocusedApp=",
    ] {
        for line in text.lines() {
            let Some(at) = line.find(key) else {
                continue;
            };
            for token in line[at + key.len()..].split_whitespace() {
                if let Some((package, rest)) = token.split_once('/')
                    && !package.is_empty()
                    && package.chars().all(is_package_char)
                    && !rest.is_empty()
                {
                    return Some(package.to_owned());
                }
            }
        }
    }
    None
}

/// Asks an emulator that says it finished booting for what [`home_shows`] reads.
pub const HOME_QUESTION: &str = "echo set_up=$(settings get global device_provisioned); \
     echo home=$(cmd package resolve-activity --brief -a android.intent.action.MAIN \
     -c android.intent.category.HOME | tail -n 1); dumpsys window | grep mCurrentFocus";

/// What [`home_shows`] says of a slow machine: Android asks whether to close an app that has not
/// answered for some seconds, and the question stays until somebody answers.
pub const NOT_RESPONDING: &str = "Android's dialog about an app that does not respond is in front";

/// Whether a booted device shows its home screen, from the answer to [`HOME_QUESTION`]; what is
/// missing otherwise. `sys.boot_completed` comes seconds earlier: Android then still unlocks the
/// user behind a stand-in home screen, sets the device up and starts the real one. Until that is
/// up, an app does not start or is covered by it, and keys go astray.
pub fn home_shows(text: &str) -> Result<(), &'static str> {
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .map(str::trim)
    };
    if value("set_up=") == Some("0") {
        return Err("Android is still setting the device up");
    }
    let home = value("home=").and_then(|home| home.split_once('/'));
    let Some((package, activity)) = home else {
        return Err("Android does not name its home screen yet");
    };
    if activity.ends_with(".FallbackHome") {
        return Err("Android has not unlocked its user yet");
    }
    let focused = text.lines().any(|line| {
        line.contains("mCurrentFocus=") && foreground_package(line).as_deref() == Some(package)
    });
    if focused {
        Ok(())
    } else if text.contains(" Application Not Responding: ") {
        Err(NOT_RESPONDING)
    } else if text.contains(" Application Error: ") {
        Err("Android's dialog about an app that crashed is in front")
    } else if text.contains("mCurrentFocus=null") {
        Err("no window is in front")
    } else {
        Err("another window is in front of its home screen")
    }
}

/// Whether the on-screen keyboard is up, from `dumpsys input_method` ("mInputShown=true",
/// "mImeWindowVis=0x3", bit 1 visible). `None` when the output says nothing about it.
pub fn keyboard_shown(text: &str) -> Option<bool> {
    let mut seen = false;
    for part in text.split_whitespace() {
        if part.starts_with("mInputShown=") || part.starts_with("isInputShown=") {
            seen = true;
            if part.ends_with("=true") {
                return Some(true);
            }
        } else if let Some(value) = part.strip_prefix("mImeWindowVis=") {
            let flags = match value.strip_prefix("0x") {
                Some(hex) => i64::from_str_radix(hex, 16).ok(),
                None => value.parse().ok(),
            };
            if let Some(flags) = flags {
                seen = true;
                if flags & 0x2 != 0 {
                    return Some(true);
                }
            }
        }
    }
    seen.then_some(false)
}

/// The package names among `ps -A -o NAME`, each once, in order: "com.example.app:service"
/// gives "com.example.app"; kernel threads and daemons are left out.
pub fn running_packages(text: &str) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for line in text.lines() {
        let name = line.trim();
        let base = name.split(':').next().unwrap_or("");
        if base.contains('.')
            && !base.starts_with('/')
            && !base.starts_with('[')
            && base
                .chars()
                .all(|c| c.is_alphanumeric() || c == '.' || c == '_')
            && !result.iter().any(|known| known == base)
        {
            result.push(base.to_owned());
        }
    }
    result
}

/// `cmd package resolve-activity --brief`: the last line is "com.example/.MainActivity".
pub fn launchable_activity(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|line| line.contains('/') && !line.contains(' '))
        .map(str::to_owned)
}

/// Why `pm install` failed, or `None` when it printed "Success".
pub fn install_failure(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.ends_with("Success") {
        return None;
    }
    if let Some(at) = trimmed.find("Failure [")
        && let Some(end) = trimmed[at + 9..].find(']')
    {
        return Some(trimmed[at + 9..at + 9 + end].to_owned());
    }
    Some(if trimmed.is_empty() {
        "the installer printed nothing".into()
    } else {
        trimmed.to_owned()
    })
}

/// A readable name for a package without a label: `com.android.settings` gives "Settings".
pub fn friendly_app_name(package: &str) -> String {
    let parts: Vec<&str> = package.split('.').collect();
    let Some(tail) = parts.last().filter(|tail| !tail.is_empty()) else {
        return package.to_owned();
    };
    let candidate = if ["android", "app", "mobile", "client"]
        .contains(&tail.to_lowercase().as_str())
        && parts.len() >= 2
    {
        parts[parts.len() - 2]
    } else {
        tail
    };
    let spaced = candidate.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => spaced,
    }
}

// MARK: Logs

fn log_level(letter: &str) -> LogLevel {
    match letter {
        "V" | "D" => LogLevel::Debug,
        "I" => LogLevel::Info,
        "W" => LogLevel::Notice,
        "E" => LogLevel::Error,
        "F" | "S" => LogLevel::Fault,
        _ => LogLevel::Notice,
    }
}

/// The logcat priority letter for the lowest level a filter wants.
pub fn logcat_priority(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Debug => "V",
        LogLevel::Info => "I",
        LogLevel::Notice => "W",
        LogLevel::Error => "E",
        LogLevel::Fault => "F",
    }
}

/// One line of `logcat -v threadtime -v epoch`: "1733300000.123  1234  5678 I Tag: text". (The
/// host always asks for the epoch form, so the year-less form is not read here.)
pub fn log_entry(line: &str) -> Option<LogEntry> {
    let mut rest = line.trim_start();
    let mut next = || {
        let word_end = rest.find(char::is_whitespace)?;
        let word = &rest[..word_end];
        rest = rest[word_end..].trim_start();
        Some(word)
    };
    let time = next()?;
    let pid = next()?;
    let _tid = next()?;
    let level = next()?;
    let (seconds, fraction) = time.split_once('.')?;
    let seconds: u64 = seconds.parse().ok()?;
    if fraction.is_empty() || !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let nanos = format!("{fraction:0<9}")[..9].parse::<u32>().ok()?;
    let pid: i32 = pid.parse().ok()?;
    if level.len() != 1 || !"VDIWEFS".contains(level) {
        return None;
    }
    let (tag, message) = rest.split_once(':')?;
    let tag = tag.trim_end();
    let message = message.strip_prefix(' ').unwrap_or(message);
    Some(LogEntry {
        date_is_estimated: false,
        date: UNIX_EPOCH + Duration::new(seconds, nanos),
        level: log_level(level),
        process: tag.to_owned(),
        process_id: Some(pid),
        subsystem: None,
        category: Some(tag.to_owned()),
        message: message.to_owned(),
    })
}

/// The pid-to-name table of `ps -A -o PID,UID,NAME`, which logcat lines are resolved against.
#[derive(Debug, Default, Clone)]
pub struct LogProcesses {
    names: HashMap<i32, String>,
    system_server: Option<i32>,
}

impl LogProcesses {
    pub fn new(listing: &str) -> Self {
        let mut processes = Self::default();
        for line in listing.lines() {
            let mut fields = line.split_whitespace();
            let (Some(pid), Some(uid), Some(name)) = (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Ok(pid) = pid.parse::<i32>() else {
                continue;
            };
            if pid <= 0 {
                continue;
            }
            processes.names.insert(pid, name.to_owned());
            if uid == "1000" && name == "system_server" {
                processes.system_server = Some(pid);
            }
        }
        processes
    }

    /// The logcat command: recent lines, plus process starts and deaths when the filter names
    /// a process.
    pub fn command(filter: &tether_core::model::LogFilter) -> String {
        let events = if filter.process.is_some() {
            " -b default -b events am_proc_start:I am_proc_died:I"
        } else {
            ""
        };
        format!(
            "logcat -v threadtime -v epoch -d -t 20000{events} *:{}",
            logcat_priority(filter.minimum_level)
        )
    }

    /// The entry with its process name, when it passes `filter`. Reading backwards, a death is a
    /// start and the other way round.
    pub fn resolve(
        &mut self,
        entry: LogEntry,
        filter: &tether_core::model::LogFilter,
        backwards: bool,
    ) -> Option<LogEntry> {
        let pid = entry.process_id?;
        if filter.process.is_some()
            && Some(pid) == self.system_server
            && let Some((changed, name, started)) = lifecycle(&entry)
        {
            if started != backwards {
                self.names.insert(changed, name);
            } else if self.names.get(&changed) == Some(&name) {
                self.names.remove(&changed);
            }
            return None;
        }
        let mut resolved = entry;
        if let Some(name) = self.names.get(&pid) {
            resolved.process = name.clone();
        } else if filter.process.is_some() {
            return None;
        }
        filter.matches(&resolved).then_some(resolved)
    }
}

fn lifecycle(entry: &LogEntry) -> Option<(i32, String, bool)> {
    let started = entry.category.as_deref() == Some("am_proc_start");
    if !started && entry.category.as_deref() != Some("am_proc_died") {
        return None;
    }
    let inner = entry.message.strip_prefix('[')?.strip_suffix(']')?;
    let fields: Vec<&str> = inner.splitn(5, ',').collect();
    if fields.len() < if started { 5 } else { 3 } {
        return None;
    }
    fields[0].parse::<u32>().ok()?;
    let pid: i32 = fields[1].parse().ok().filter(|pid| *pid > 0)?;
    if started {
        fields[2].parse::<u32>().ok()?;
    }
    let name = fields[if started { 3 } else { 2 }];
    if name.is_empty() || name.len() > 255 {
        return None;
    }
    Some((pid, name.to_owned(), started))
}

// MARK: Settings

/// `cmd uimode night`: "Night mode: yes" / "no" / "auto".
pub fn night_mode(text: &str) -> Option<Appearance> {
    let at = text.find("Night mode:")?;
    let word = text[at + "Night mode:".len()..].split_whitespace().next()?;
    Some(if word == "yes" {
        Appearance::Dark
    } else {
        Appearance::Light
    })
}

/// The Android font scale closest to each text size.
pub fn font_scale(size: ContentSize) -> f64 {
    match size {
        ContentSize::ExtraSmall => 0.8,
        ContentSize::Small => 0.85,
        ContentSize::Medium => 0.9,
        ContentSize::Large => 1.0,
        ContentSize::ExtraLarge => 1.15,
        ContentSize::ExtraExtraLarge => 1.3,
        ContentSize::ExtraExtraExtraLarge => 1.5,
        ContentSize::AccessibilityMedium => 1.7,
        ContentSize::AccessibilityLarge => 1.85,
        ContentSize::AccessibilityExtraLarge => 2.0,
        ContentSize::AccessibilityExtraExtraLarge => 2.25,
        ContentSize::AccessibilityExtraExtraExtraLarge => 2.5,
    }
}

/// The text size whose font scale is nearest `scale`.
pub fn content_size(scale: f64) -> ContentSize {
    ContentSize::ALL
        .into_iter()
        .min_by(|a, b| {
            (font_scale(*a) - scale)
                .abs()
                .total_cmp(&(font_scale(*b) - scale).abs())
        })
        .unwrap_or(ContentSize::Large)
}

/// `accessibility_display_daltonizer` for a filter (`None` for no filter).
pub fn daltonizer_mode(filter: ColorFilter) -> Option<u8> {
    match filter {
        ColorFilter::None => None,
        ColorFilter::Grayscale => Some(0),
        ColorFilter::Protanopia => Some(11),
        ColorFilter::Deuteranopia => Some(12),
        ColorFilter::Tritanopia => Some(13),
    }
}

pub fn color_filter(enabled: bool, mode: Option<i64>) -> ColorFilter {
    if !enabled {
        return ColorFilter::None;
    }
    match mode {
        Some(0) => ColorFilter::Grayscale,
        Some(11) => ColorFilter::Protanopia,
        Some(12) => ColorFilter::Deuteranopia,
        Some(13) => ColorFilter::Tritanopia,
        _ => ColorFilter::None,
    }
}

/// "volume is 7 in range [0..15]" as (7, 15).
pub fn media_volume(text: &str) -> Option<(u32, u32)> {
    let at = text.find("volume is ")?;
    let rest = &text[at + "volume is ".len()..];
    let current: u32 = rest.split_whitespace().next()?.parse().ok()?;
    let range = &rest[rest.find("[")? + 1..];
    let max: u32 = range[range.find("..")? + 2..range.find(']')?]
        .parse()
        .ok()?;
    (max > 0).then_some((current, max))
}

/// A `settings get` value, `None` for "null" or nothing.
pub fn setting(text: Option<&str>) -> Option<&str> {
    let trimmed = text?.trim();
    (!trimmed.is_empty() && trimmed != "null").then_some(trimmed)
}

/// Whether Wi-Fi is on, from `cmd wifi status` or else the `wifi_on` setting (2 is on again
/// while airplane mode is on).
pub fn wifi_is_on(status: Option<&str>, setting_value: Option<&str>) -> bool {
    match status.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("wifi is enabled") => true,
        Some("wifi is disabled") => false,
        _ => setting(setting_value).and_then(|v| v.parse::<i64>().ok()) == Some(2),
    }
}

/// `-AppleLanguages (fr)` or `-AppleLocale fr_FR` from launch arguments, as a BCP 47 tag for
/// `cmd locale set-app-locales` (Android 13 and later).
pub fn locale_override(options: &AppLaunchOptions) -> Option<String> {
    let arguments = &options.arguments;
    if let Some(index) = arguments.iter().position(|a| a == "-AppleLanguages")
        && let Some(raw) = arguments.get(index + 1)
    {
        let raw = raw
            .trim_matches(|c| "() \"'".contains(c))
            .split(',')
            .next()
            .unwrap_or("")
            .trim();
        if !raw.is_empty() {
            return Some(raw.replace('_', "-"));
        }
    }
    if let Some(index) = arguments.iter().position(|a| a == "-AppleLocale")
        && let Some(raw) = arguments.get(index + 1)
    {
        let raw = raw.trim();
        if !raw.is_empty() {
            return Some(raw.replace('_', "-"));
        }
    }
    None
}

// MARK: Input

/// Android's system keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidKey {
    Home,
    Back,
    AppSwitch,
    Power,
    VolumeUp,
    VolumeDown,
    Assist,
    Menu,
}

impl AndroidKey {
    /// `KeyEvent.KEYCODE_*`.
    pub fn key_code(self) -> u32 {
        match self {
            Self::Home => 3,
            Self::Back => 4,
            Self::AppSwitch => 187,
            Self::Power => 26,
            Self::VolumeUp => 24,
            Self::VolumeDown => 25,
            Self::Assist => 219,
            Self::Menu => 82,
        }
    }

    /// The emulator's gRPC key name, for the keys that have one.
    pub fn grpc_name(self) -> Option<&'static str> {
        match self {
            Self::Home => Some("GoHome"),
            Self::Back => Some("GoBack"),
            Self::AppSwitch => Some("AppSwitch"),
            Self::Power => Some("Power"),
            Self::VolumeUp => Some("AudioVolumeUp"),
            Self::VolumeDown => Some("AudioVolumeDown"),
            Self::Assist | Self::Menu => None,
        }
    }

    pub fn raw_name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Back => "back",
            Self::AppSwitch => "appSwitch",
            Self::Power => "power",
            Self::VolumeUp => "volumeUp",
            Self::VolumeDown => "volumeDown",
            Self::Assist => "assist",
            Self::Menu => "menu",
        }
    }

    /// `None` for the Apple Watch buttons, which no Android device has.
    pub fn for_button(button: HardwareButton) -> Option<Self> {
        match button {
            HardwareButton::Home => Some(Self::Home),
            HardwareButton::Lock => Some(Self::Power),
            HardwareButton::VolumeUp => Some(Self::VolumeUp),
            HardwareButton::VolumeDown => Some(Self::VolumeDown),
            HardwareButton::Siri => Some(Self::Assist),
            HardwareButton::AppSwitcher => Some(Self::AppSwitch),
            HardwareButton::Side | HardwareButton::Action => None,
        }
    }
}

/// The Android key code for a USB HID usage, for typing through `input keyevent`.
pub fn android_key_code(usage: u16) -> Option<u32> {
    let usage = u32::from(usage);
    Some(match usage {
        0x04..=0x1D => 29 + (usage - 0x04),
        0x1E..=0x26 => 8 + (usage - 0x1E),
        0x27 => 7,
        0x28 => 66,
        0x29 => 111,
        0x2A => 67,
        0x2B => 61,
        0x2C => 62,
        0x2D => 69,
        0x2E => 70,
        0x2F => 71,
        0x30 => 72,
        0x31 => 73,
        0x33 => 74,
        0x34 => 75,
        0x35 => 68,
        0x36 => 55,
        0x37 => 56,
        0x38 => 76,
        0x39 => 115,
        0x3A..=0x45 => 131 + (usage - 0x3A),
        0x4A => 122,
        0x4B => 92,
        0x4C => 112,
        0x4D => 123,
        0x4E => 93,
        0x4F => 22,
        0x50 => 21,
        0x51 => 20,
        0x52 => 19,
        0xE0 => 113,
        0xE1 => 59,
        0xE2 => 57,
        0xE3 => 117,
        0xE4 => 114,
        0xE5 => 60,
        0xE6 => 58,
        0xE7 => 118,
        _ => return None,
    })
}

/// Quotes one argument for the device's `sh`.
pub fn shell_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The most one `input text` is given. All its keys carry the time it started, and Android drops
/// a key that is ten seconds old. While the keyboard app starts for the first time, 30 characters
/// can take that long, and on a busy machine ten of them.
pub const TEXT_COMMAND_LENGTH: usize = 10;

/// The `input text` command that types the beginning of `text`, which holds no line break and is not
/// empty, and how many characters that is: at most `most`. `input text` reads `%s` as a space, so
/// the command ends within a `%s` of the text itself.
pub fn text_command(text: &[char], most: usize) -> (String, usize) {
    let most = text.len().min(most.max(1));
    let length = text[..most]
        .windows(2)
        .position(|pair| pair == ['%', 's'])
        .map_or(most, |percent| percent + 1);
    let piece: String = text[..length].iter().collect();
    let command = format!("input text {}", shell_quoted(&piece.replace(' ', "%s")));
    (command, length)
}

/// The `am` command that follows `url` as tapping a link does. An intent URL that names a
/// component or a selector is refused, so the device chooses the app.
pub fn open_url_command(url: &str) -> Result<String, String> {
    let scheme = url.split(':').next().unwrap_or("").to_lowercase();
    if scheme != "intent" && scheme != "android-app" {
        return Ok(format!(
            "am start -a android.intent.action.VIEW -d {}",
            shell_quoted(url)
        ));
    }
    if let Some(hash) = url.rfind('#') {
        let fragment = &url[hash..];
        if !fragment.starts_with("#Intent;") {
            return Err("An intent URL's part after # must start with \"Intent;\".".into());
        }
        if fragment
            .split(';')
            .any(|part| part.starts_with("component=") || part == "SEL")
        {
            return Err("An intent URL opened here cannot name a component or a selector: the device chooses the app.".into());
        }
    }
    Ok(format!(
        "am start -c android.intent.category.BROWSABLE {}",
        shell_quoted(url)
    ))
}

/// What `am start` said when it started nothing: its "Error:" lines, which count even when it
/// exits with status 0.
pub fn activity_start_failure(output: &str) -> Option<String> {
    let errors: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with("Error:"))
        .collect();
    (!errors.is_empty()).then(|| errors.join(" "))
}

// MARK: Emulator console

/// `network status`: speeds in bits/s and latencies in ms. `None` when a line is missing.
pub fn network_status(text: &str) -> Option<(NetworkSpeed, NetworkLatency)> {
    let value = |label: &str| -> Option<f64> {
        text.lines().find_map(|line| {
            let line = line.trim();
            let rest = line
                .to_lowercase()
                .strip_prefix(&format!("{label}:"))
                .map(str::to_owned)?;
            rest.split_whitespace().next()?.parse().ok()
        })
    };
    let kbps = |bits: f64| (bits / 100.0).round() / 10.0;
    Some((
        NetworkSpeed {
            upload_kbps: kbps(value("upload speed")?),
            download_kbps: kbps(value("download speed")?),
        },
        NetworkLatency::new(
            value("minimum latency")? as u32,
            value("maximum latency")? as u32,
        ),
    ))
}

/// `gsm status`: the data and voice registrations ("unregistered" is off).
pub fn cellular_status(text: &str) -> (Option<CellularState>, Option<CellularState>) {
    let state = |label: &str| {
        text.lines().find_map(|line| {
            let line = line.trim().to_lowercase();
            let word = line.strip_prefix(&format!("{label}:"))?.trim().to_owned();
            if word == "unregistered" {
                return Some(CellularState::Off);
            }
            CellularState::ALL
                .into_iter()
                .find(|state| state.as_str() == word)
        })
    };
    (state("gsm data state"), state("gsm voice state"))
}

/// An emulated battery as `power display` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub level: u8,
    pub charger: Charger,
    pub status: BatteryStatus,
    pub health: BatteryHealth,
}

pub fn battery(text: &str) -> Option<Battery> {
    let mut values = HashMap::new();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once(':') {
            values.insert(key.trim().to_lowercase(), value.trim().to_lowercase());
        }
    }
    let level: u8 = values.get("capacity")?.parse().ok()?;
    let status = match values.get("status").map(String::as_str) {
        Some("charging") => BatteryStatus::Charging,
        Some("discharging") => BatteryStatus::Discharging,
        Some("not charging" | "not-charging") => BatteryStatus::NotCharging,
        Some("full") => BatteryStatus::Full,
        _ => BatteryStatus::Unknown,
    };
    let health = match values.get("health").map(String::as_str) {
        Some("overheat" | "overheated") => BatteryHealth::Overheat,
        Some("dead") => BatteryHealth::Dead,
        Some("overvoltage" | "over voltage") => BatteryHealth::Overvoltage,
        Some("failure" | "unspecified failure" | "failed") => BatteryHealth::Failure,
        _ => BatteryHealth::Good,
    };
    Some(Battery {
        level: level.min(100),
        charger: if values.get("ac").map(String::as_str) == Some("online") {
            Charger::Ac
        } else {
            Charger::None
        },
        status,
        health,
    })
}

/// A message as `sms send` reads it: one line, `\\` and `\n` for a backslash and a newline, and
/// a character beyond the first plane as its two UTF-16 units.
pub fn sms_escaped(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        match c {
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            c if u32::from(c) > 0xFFFF => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    result.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => result.push(c),
        }
    }
    result
}

/// Whether `number` is an optional "+" and 1 to 15 digits.
pub fn is_phone_number(number: &str) -> bool {
    let digits = number.strip_prefix('+').unwrap_or(number);
    (1..=15).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
}

/// Whether `text` is 1 to 500 UTF-16 units with no control characters other than newlines.
pub fn is_message_text(text: &str) -> bool {
    !text.is_empty()
        && text.encode_utf16().count() <= 500
        && text.chars().all(|c| c == '\n' || !c.is_control())
}

/// Seconds since 1970, for comparing log times.
pub fn since_epoch(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

// MARK: Console commands

/// `14.4`, `500`.
fn console_number(value: f64) -> String {
    if value == value.round() {
        format!("{}", value as i64)
    } else {
        format!("{value:.1}")
    }
}

/// `network speed <preset>` or `network speed <upload>:<download>` in kbps.
pub fn network_speed_command(speed: NetworkSpeed) -> String {
    match speed.preset_name() {
        Some(preset) => format!("network speed {preset}"),
        None => format!(
            "network speed {}:{}",
            console_number(speed.upload_kbps),
            console_number(speed.download_kbps)
        ),
    }
}

/// `network delay <preset>` or `network delay <minimum>:<maximum>` in milliseconds.
pub fn network_delay_command(latency: NetworkLatency) -> String {
    match latency.preset_name() {
        Some(preset) => format!("network delay {preset}"),
        None => format!(
            "network delay {}:{}",
            latency.minimum_ms, latency.maximum_ms
        ),
    }
}

/// The console command for one cellular setting.
pub fn cellular_command(setting: &DeviceSetting) -> Option<String> {
    match setting {
        DeviceSetting::CellularData(state) => Some(format!("gsm data {}", state.as_str())),
        DeviceSetting::CellularVoice(state) => Some(format!("gsm voice {}", state.as_str())),
        DeviceSetting::SignalStrength(level) => Some(format!(
            "gsm signal-profile {}",
            (*level).min(tether_core::settings::MAX_SIGNAL_STRENGTH)
        )),
        _ => None,
    }
}

/// The console command for one battery setting.
pub fn power_command(setting: &DeviceSetting) -> Option<String> {
    match setting {
        DeviceSetting::BatteryLevel(level) => Some(format!("power capacity {}", (*level).min(100))),
        DeviceSetting::Charger(Charger::Ac) => Some("power ac on".into()),
        DeviceSetting::Charger(Charger::None) => Some("power ac off".into()),
        DeviceSetting::BatteryStatus(status) => Some(format!("power status {}", status.as_str())),
        DeviceSetting::BatteryHealth(health) => Some(format!("power health {}", health.as_str())),
        _ => None,
    }
}

/// The console command for an outside event, or `None` when its number, message or finger is
/// outside the limits, so that nothing typed reaches the console as a command of its own.
pub fn event_command(event: &tether_core::model::EmulatorEvent) -> Option<String> {
    use tether_core::model::EmulatorEvent;
    match event {
        EmulatorEvent::IncomingCall { number } => {
            is_phone_number(number).then(|| format!("gsm call {number}"))
        }
        EmulatorEvent::EndCall { number } => {
            is_phone_number(number).then(|| format!("gsm cancel {number}"))
        }
        EmulatorEvent::IncomingSms { number, text } => (is_phone_number(number)
            && is_message_text(text))
        .then(|| format!("sms send {number} {}", sms_escaped(text))),
        EmulatorEvent::FingerprintTouch { finger } => (1..=10)
            .contains(finger)
            .then(|| format!("finger touch {finger}")),
    }
}

/// `mSignalStrength=` from `dumpsys telephony.registry`: the level Android shows, 0 to 4. With
/// a `primary=` radio named, only that radio's part counts.
pub fn signal_level(line: &str) -> Option<u8> {
    let start = line.find("mSignalStrength=")? + "mSignalStrength=".len();
    let text = &line[start..];
    let mut scope = text;
    if let Some(at) = text.find("primary=CellSignalStrength") {
        let name: String = text[at + "primary=".len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if let Some(named) = text.find(&format!("={name}:")) {
            let rest = &text[named + name.len() + 2..];
            let end = section_end(rest).unwrap_or(rest.len());
            scope = &rest[..end];
        }
    }
    let bytes = scope.as_bytes();
    let mut best: Option<u8> = None;
    for word in ["mLevel", "level"] {
        let mut from = 0;
        while let Some(found) = scope[from..].find(word) {
            let at = from + found;
            from = at + word.len();
            let before_ok = at == 0 || !is_word(bytes[at - 1]);
            if !before_ok {
                continue;
            }
            let rest = scope[at + word.len()..].trim_start();
            let Some(rest) = rest.strip_prefix('=') else {
                continue;
            };
            let rest = rest.trim_start().as_bytes();
            if let Some(&digit) = rest.first()
                && (b'0'..=b'4').contains(&digit)
                && rest.get(1).is_none_or(|&next| !is_word(next))
            {
                best = best.max(Some(digit - b'0'));
            }
        }
    }
    best
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Where the next `,mName=` or `,primary=` starts.
fn section_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find(|&index| {
        if bytes[index] != b',' {
            return false;
        }
        let rest = &text[index + 1..];
        if rest.starts_with("primary=") {
            return true;
        }
        let mut chars = rest.chars();
        chars.next() == Some('m')
            && chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && rest.find('=').is_some_and(|eq| {
                rest[..eq]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry's line, as in the Swift driver's `EmulatorCellularTests`.
    fn registry_line(wcdma: u8, lte: u8, primary: Option<&str>) -> String {
        let end = primary.map_or("}".to_owned(), |primary| format!(",primary={primary}}}"));
        format!(
            "    mSignalStrength=SignalStrength:{{mCdma=CellSignalStrengthCdma: cdmaDbm=2147483647 level=0,\
             mGsm=CellSignalStrengthGsm: rssi=2147483647 ber=2147483647 mTa=2147483647 mLevel=0,\
             mWcdma=CellSignalStrengthWcdma: ss=-81 ber=2147483647 rscp=2147483647 ecno=2147483647 level={wcdma},\
             mLte=CellSignalStrengthLte: rssi=2147483647 level={lte} parametersUseForLevel=0,\
             mNr=CellSignalStrengthNr:{{ csiRsrp = 2147483647 csiCqiReport = [] level = 0 parametersUseForLevel = 0 }}{end}\n"
        )
    }

    #[test]
    fn the_signal_level_is_the_primary_technologys() {
        let level = |w, l, p| signal_level(&registry_line(w, l, p));
        assert_eq!(level(3, 0, Some("CellSignalStrengthWcdma")), Some(3));
        assert_eq!(level(3, 1, Some("CellSignalStrengthLte")), Some(1));
        assert_eq!(level(4, 4, Some("CellSignalStrengthGsm")), Some(0));
        assert_eq!(level(4, 4, Some("CellSignalStrengthNr")), Some(0));
        assert_eq!(level(2, 1, None), Some(2));
        assert_eq!(signal_level(""), None);
        assert_eq!(
            signal_level(
                "    mSignalStrength=SignalStrength: 99 0 -120 -160 -120 -1 -1 99 2147483647"
            ),
            None
        );
    }

    #[test]
    fn builds_console_commands_within_their_limits() {
        assert_eq!(
            network_speed_command(NetworkSpeed::new(14.4, 14.4)),
            "network speed gsm"
        );
        assert_eq!(
            network_speed_command(NetworkSpeed::new(100.0, 250.5)),
            "network speed 100:250.5"
        );
        assert_eq!(
            power_command(&DeviceSetting::BatteryLevel(150)).as_deref(),
            Some("power capacity 100")
        );
        use tether_core::model::EmulatorEvent;
        assert_eq!(
            event_command(&EmulatorEvent::IncomingSms {
                number: "+15550100".into(),
                text: "hi\nthere".into()
            })
            .as_deref(),
            Some("sms send +15550100 hi\\nthere")
        );
        assert!(
            event_command(&EmulatorEvent::IncomingCall {
                number: "1; kill".into()
            })
            .is_none()
        );
        assert!(event_command(&EmulatorEvent::FingerprintTouch { finger: 11 }).is_none());
    }

    fn fixture(name: &str) -> String {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../Packages/TetherAndroid/Tests/TetherAndroidTests/Fixtures/"
        );
        std::fs::read_to_string(format!("{path}{name}")).unwrap()
    }

    #[test]
    fn reads_screen_size_and_density() {
        let text = fixture("wm-size-density.txt");
        assert!(screen_size(&text).is_some());
        assert!(density(&text).is_some());
        let overridden = "Physical size: 1080x2340\nOverride size: 720x1560\nPhysical density: 440\nOverride density: 320";
        assert_eq!(screen_size(overridden), Some((720, 1560)));
        assert_eq!(density(overridden), Some(320));
        assert_eq!(scale(440), 2.75);
    }

    #[test]
    fn reads_the_display_rotation() {
        assert_eq!(
            display_rotation(&fixture("window-displays-rotation-90.txt")),
            Some(1)
        );
        assert_eq!(display_rotation("  mRotation=3 mAltOrientation"), Some(3));
        assert_eq!(display_rotation("nothing"), None);
        // The second display is the one a live screen is taken from.
        let own = "  Display: mDisplayId=0 (organized)\n    mCurrentRotation=ROTATION_90\n";
        let other = "  Display: mDisplayId=12\n    mRotation=0 mDisplayInfoOverlay\n    mCurrentRotation=ROTATION_0\n";
        assert_eq!(display_rotation(&format!("{own}{other}")), Some(1));
        assert_eq!(display_rotation(&format!("{other}{own}")), Some(1));
        assert_eq!(orientation(1), DeviceOrientation::LandscapeLeft);
        assert_eq!(orientation(-1), DeviceOrientation::LandscapeRight);
    }

    #[test]
    fn reads_packages() {
        let apps = packages(&fixture("packages.txt"));
        assert!(!apps.is_empty());
        assert!(
            apps.windows(2)
                .all(|pair| pair[0].bundle_id <= pair[1].bundle_id)
        );
        let line = "package:/data/app/~~x/com.example.app-1/base.apk=com.example.app versionCode:3 uid:10123\npackage:/system/app/Settings/Settings.apk=com.android.settings versionCode:35";
        let apps = packages(line);
        assert_eq!(apps[0].bundle_id, "com.android.settings");
        assert!(apps[0].is_system_app);
        assert_eq!(apps[0].name, "Settings");
        assert_eq!(apps[1].version.as_deref(), Some("3"));
        assert!(apps[1].is_developer_app);
        assert_eq!(apps[1].name, "Example");
    }

    #[test]
    fn reads_the_foreground_package() {
        assert!(foreground_package(&fixture("activity-resumed.txt")).is_some());
        assert_eq!(
            foreground_package(
                "  mResumedActivity: ActivityRecord{1f u0 com.example.app/.Main t12}"
            ),
            Some("com.example.app".into())
        );
        assert_eq!(foreground_package("mResumedActivity: null"), None);
    }

    #[test]
    fn a_device_is_ready_once_its_real_home_screen_is_in_front() {
        let answer = |set_up: &str, home: &str, focus: &str| {
            home_shows(&format!(
                "set_up={set_up}\nhome={home}\n  mCurrentFocus={focus}\n"
            ))
        };
        let launcher = "com.example.launcher/.Launcher";
        let shown = "Window{d56fc85 u0 com.example.launcher/com.example.launcher.Launcher}";
        assert_eq!(answer("1", launcher, shown), Ok(()));
        // What a new emulator says in the seconds after `sys.boot_completed`, in this order.
        let stand_in = "Window{4d1dafe u0 com.android.settings/com.android.settings.FallbackHome}";
        for (set_up, home, focus) in [
            ("0", "com.android.settings/.FallbackHome", stand_in),
            ("1", "com.android.settings/.FallbackHome", stand_in),
            ("0", "com.example.setup/.DefaultActivity", "null"),
            ("1", launcher, "null"),
            ("1", launcher, "Window{1f u0 ImmersiveModeConfirmation}"),
            (
                "1",
                launcher,
                "Window{2f u0 Application Not Responding: com.android.systemui}",
            ),
            ("1", launcher, "Window{3f u0 com.example.app/.Main}"),
            ("1", "No activity found", "null"),
        ] {
            assert!(
                answer(set_up, home, focus).is_err(),
                "{set_up} {home} {focus}"
            );
        }
        assert!(home_shows("").is_err());
        let dialog = "Window{2f u0 Application Not Responding: com.android.systemui}";
        assert_eq!(answer("1", launcher, dialog), Err(NOT_RESPONDING));
    }

    #[test]
    fn tells_whether_the_keyboard_shows() {
        assert_eq!(keyboard_shown("mInputShown=true"), Some(true));
        assert_eq!(
            keyboard_shown("mInputShown=false mImeWindowVis=0x1"),
            Some(false)
        );
        assert_eq!(keyboard_shown("mImeWindowVis=0x3"), Some(true));
        assert_eq!(keyboard_shown("nothing here"), None);
    }

    #[test]
    fn reads_running_packages_and_launchers() {
        assert_eq!(
            running_packages(
                "NAME\ninit\n[kworker/0]\ncom.example.app\ncom.example.app:svc\n/system/bin/logd"
            ),
            vec!["com.example.app".to_owned()]
        );
        assert_eq!(
            launchable_activity(&fixture("resolve-activity.txt")).map(|c| c.contains('/')),
            Some(true)
        );
    }

    #[test]
    fn reads_install_results() {
        assert_eq!(
            install_failure("Performing Streamed Install\nSuccess\n"),
            None
        );
        assert_eq!(
            install_failure("Failure [INSTALL_FAILED_INVALID_APK]"),
            Some("INSTALL_FAILED_INVALID_APK".into())
        );
        assert_eq!(
            install_failure(""),
            Some("the installer printed nothing".into())
        );
    }

    #[test]
    fn reads_epoch_log_lines() {
        let text = fixture("logcat-epoch.txt");
        let entries: Vec<LogEntry> = text.lines().filter_map(log_entry).collect();
        assert!(!entries.is_empty());
        let entry = log_entry("1733300000.123  1234  5678 E MyTag: it broke: badly").unwrap();
        assert_eq!(entry.level, LogLevel::Error);
        assert_eq!(entry.process_id, Some(1234));
        assert_eq!(entry.category.as_deref(), Some("MyTag"));
        assert_eq!(entry.message, "it broke: badly");
        assert!((since_epoch(entry.date) - 1_733_300_000.123).abs() < 0.001);
    }

    #[test]
    fn resolves_log_processes_by_pid() {
        let mut processes = LogProcesses::new(
            "PID UID NAME\n  1234 10123 com.example.app\n 600 1000 system_server",
        );
        let filter = tether_core::model::LogFilter {
            minimum_level: LogLevel::Debug,
            ..Default::default()
        };
        let entry = log_entry("1733300000.123  1234  5678 I Tag: hello").unwrap();
        assert_eq!(
            processes.resolve(entry, &filter, true).unwrap().process,
            "com.example.app"
        );
    }

    #[test]
    fn reads_settings_values() {
        let text = fixture("uimode-fontscale.txt");
        let _ = night_mode(&text);
        assert_eq!(night_mode("Night mode: yes"), Some(Appearance::Dark));
        assert_eq!(content_size(1.0), ContentSize::Large);
        assert_eq!(content_size(1.3), ContentSize::ExtraExtraLarge);
        assert_eq!(media_volume("volume is 7 in range [0..15]"), Some((7, 15)));
        assert_eq!(setting(Some("null\n")), None);
        assert!(wifi_is_on(Some("Wifi is enabled"), None));
        assert!(wifi_is_on(None, Some("2")));
    }

    #[test]
    fn types_text_in_quoted_pieces() {
        let first = |text: &str, most| {
            let text: Vec<char> = text.chars().collect();
            let (command, length) = text_command(&text, most);
            (
                command.strip_prefix("input text ").unwrap().to_owned(),
                length,
            )
        };
        assert_eq!(first("a b", 10), ("'a%sb'".to_owned(), 3));
        assert_eq!(first("a b", 2), ("'a%s'".to_owned(), 2));
        assert_eq!(first("a b", 0), ("'a'".to_owned(), 1));
        assert_eq!(first("100%sure", 10), ("'100%'".to_owned(), 4));
        assert_eq!(first("100%sure", 4), ("'100%'".to_owned(), 4));
        assert_eq!(first("sure", 10), ("'sure'".to_owned(), 4));
        assert_eq!(first("it's", 10), ("'it'\\''s'".to_owned(), 4));
    }

    #[test]
    fn opens_links_without_naming_a_component() {
        assert_eq!(
            open_url_command("https://example.com").unwrap(),
            "am start -a android.intent.action.VIEW -d 'https://example.com'"
        );
        assert!(open_url_command("intent://x#Intent;component=a/b;end").is_err());
        assert!(open_url_command("intent://x#Other").is_err());
        assert!(open_url_command("intent://x#Intent;scheme=https;end").is_ok());
        assert_eq!(
            activity_start_failure("Starting\nError: Activity not started"),
            Some("Error: Activity not started".into())
        );
    }

    #[test]
    fn reads_console_replies() {
        let (speed, latency) = network_status("Current network status:\n  download speed:   14400 bits/s (1.8 KB/s)\n  upload speed:      14400 bits/s (1.8 KB/s)\n  minimum latency:  150 ms\n  maximum latency:  550 ms\n").unwrap();
        assert_eq!(speed.upload_kbps, 14.4);
        assert_eq!(latency, NetworkLatency::new(150, 550));
        assert_eq!(
            cellular_status("gsm voice state: home\ngsm data state:  unregistered"),
            (Some(CellularState::Off), Some(CellularState::Home))
        );
        let battery =
            battery("AC: online\nstatus: Charging\nhealth: Good\npresent: true\ncapacity: 80")
                .unwrap();
        assert_eq!(battery.level, 80);
        assert_eq!(battery.charger, Charger::Ac);
        assert_eq!(battery.status, BatteryStatus::Charging);
    }

    #[test]
    fn escapes_messages_and_checks_numbers() {
        assert_eq!(sms_escaped("a\\b\nc"), "a\\\\b\\nc");
        assert_eq!(sms_escaped("😀"), "\\ud83d\\ude00");
        assert!(is_phone_number("+15551234567"));
        assert!(!is_phone_number("555 1234"));
        assert!(!is_phone_number("5551234\nkill"));
        assert!(is_message_text("hello\nthere"));
        assert!(!is_message_text("hello\rkill"));
        assert!(!is_message_text(""));
    }

    #[test]
    fn reads_the_announcement_fixture() {
        let text = fixture("running/pid_4242.ini");
        let announcement = crate::world::Announcement::parse(4242, &text);
        assert_eq!(announcement.avd_name.as_deref(), Some("TetherTest-Android"));
        assert_eq!(announcement.console_port, Some(5600));
        assert_eq!(announcement.adb_port, Some(5601));
        assert_eq!(announcement.grpc_port, Some(8600));
        assert!(announcement.grpc_token.is_some());
    }

    #[test]
    fn maps_keys() {
        assert_eq!(android_key_code(0x04), Some(29));
        assert_eq!(android_key_code(0x28), Some(66));
        assert_eq!(android_key_code(0x99), None);
        assert_eq!(
            AndroidKey::for_button(HardwareButton::Lock),
            Some(AndroidKey::Power)
        );
        assert_eq!(AndroidKey::for_button(HardwareButton::Action), None);
    }
}
