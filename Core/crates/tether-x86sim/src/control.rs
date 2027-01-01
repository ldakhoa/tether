//! Everything about a phone besides its screen and its input: settings, location, app
//! permissions, notifications and the rest, each one command of the launcher or one program run
//! inside the phone. Only a phone this person keeps has it ([`crate::local`]); one a Fleet worker
//! lends out does not.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};
use tether_core::app_actions::StatusBarOverride;
use tether_core::locale::{DeviceLocale, LocaleChange};
use tether_core::model::{DeviceError, DeviceResult, DeviceUtility};
use tether_core::settings::{
    Appearance, ContentSize, DeviceSetting, DeviceSettingsState, GeoLocation,
};
use tokio::sync::Mutex;

use crate::failure;
use crate::launcher::{Launcher, path_text, refused, unreadable};

/// How much of a long answer is read: the newest part of it.
const MAX_TAIL: u64 = 16 * 1024 * 1024;
/// How much of what a failed command says is read, and how much of it is repeated.
const MAX_COMPLAINT: u64 = 64 * 1024;
const MAX_REASON: usize = 300;

/// Where a program inside the phone finds this machine's files.
const OUTSIDE: &str = "/Volumes/SystemRoot";

const ACCESSIBILITY: &str = "com.apple.Accessibility";
const BUTTON_SHAPES: &str = "ButtonShapesEnabled";
/// UIKit plays animations ten times slower while the state of this notification is 1.
const SLOW_ANIMATIONS: &str = "com.apple.UIKit.SimulatorSlowMotionAnimationState";
/// Its state is 1 while a face or a finger is enrolled.
const ENROLLMENT: &str = "com.apple.BiometricKit.enrollmentChanged";

pub struct Control {
    launcher: Launcher,
    folder: PathBuf,
    /// The place the phone was last told it is at, which the launcher does not say.
    place: Mutex<Option<GeoLocation>>,
}

/// What `ui --json` says. A setting the runtime has not is missing or "unsupported".
#[derive(Deserialize)]
struct Looks {
    appearance: Option<String>,
    content_size: Option<String>,
    increase_contrast: Option<String>,
    reduce_transparency: Option<String>,
    reduce_motion: Option<String>,
}

impl Control {
    pub(crate) fn new(launcher: &Launcher, folder: &Path) -> Self {
        Self {
            launcher: launcher.clone(),
            folder: folder.to_owned(),
            place: Mutex::default(),
        }
    }

    /// The phone's own files.
    pub(crate) fn data(&self, path: &str) -> PathBuf {
        self.folder.join("data").join(path)
    }

    pub(crate) fn temporary(&self) -> DeviceResult<tempfile::TempDir> {
        tempfile::tempdir_in(self.launcher.scratch())
            .map_err(|_| failure("Cannot create a private folder."))
    }

    async fn execute(&self, args: &[&str], seconds: u64, input: Stdio) -> DeviceResult<File> {
        let mut command = vec!["--phone", path_text(&self.folder)?];
        command.extend_from_slice(args);
        execute(&self.launcher, &command, seconds, input).await
    }

    /// Runs a launcher command and returns what it printed, or the newest part of it.
    pub(crate) async fn read(&self, args: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        tail(self.execute(args, seconds, Stdio::null()).await?, MAX_TAIL)
    }

    pub(crate) async fn text(&self, args: &[&str], seconds: u64) -> DeviceResult<String> {
        let bytes = self.read(args, seconds).await?;
        Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
    }

    pub(crate) async fn run(&self, args: &[&str], seconds: u64) -> DeviceResult<()> {
        self.execute(args, seconds, Stdio::null()).await.map(drop)
    }

    /// Runs one of the system's own programs inside the phone.
    pub(crate) async fn inside(&self, program: &[&str], seconds: u64) -> DeviceResult<Vec<u8>> {
        let mut args = vec!["spawn"];
        args.extend_from_slice(program);
        self.read(&args, seconds).await
    }

    async fn notification_state(&self, name: &str) -> DeviceResult<bool> {
        let answer = self.inside(&["notifyutil", "-g", name], 30).await?;
        match String::from_utf8_lossy(&answer).split_whitespace().last() {
            Some("0") => Ok(false),
            Some("1") => Ok(true),
            _ => Err(failure("The simulator did not report the state.")),
        }
    }

    // MARK: Settings

    pub(crate) async fn settings(&self) -> DeviceResult<DeviceSettingsState> {
        let (looks, borders, slow) = tokio::join!(
            self.read(&["ui", "--json"], 30),
            self.button_shapes(),
            self.notification_state(SLOW_ANIMATIONS),
        );
        let looks: Looks = serde_json::from_slice(&looks?)
            .map_err(|_| failure("x86sim did not report the simulator's settings."))?;
        let switch = |value: Option<String>| match value.as_deref() {
            Some("enabled") => Some(true),
            Some("disabled") => Some(false),
            _ => None,
        };
        let appearance = looks.appearance.as_deref();
        let size = looks.content_size.as_deref();
        Ok(DeviceSettingsState {
            appearance: Appearance::ALL
                .into_iter()
                .find(|value| Some(value.as_str()) == appearance),
            content_size: ContentSize::ALL
                .into_iter()
                .find(|value| Some(value.as_str()) == size),
            increase_contrast: switch(looks.increase_contrast),
            reduce_motion: switch(looks.reduce_motion),
            reduce_transparency: switch(looks.reduce_transparency),
            show_borders: borders.ok(),
            slow_animations: slow.ok(),
            simulated_location: *self.place.lock().await,
            ..Default::default()
        })
    }

    /// Off when it was never written, as in Settings.
    async fn button_shapes(&self) -> DeviceResult<bool> {
        let exported = self
            .inside(&["defaults", "export", ACCESSIBILITY, "-"], 30)
            .await?;
        let preferences = plist::Value::from_reader(std::io::Cursor::new(exported))
            .map_err(|_| failure("The accessibility preferences could not be read."))?;
        let value = preferences
            .as_dictionary()
            .and_then(|all| all.get(BUTTON_SHAPES));
        Ok(value.is_some_and(|value| {
            value.as_boolean() == Some(true) || value.as_signed_integer() == Some(1)
        }))
    }

    pub(crate) async fn apply(&self, setting: DeviceSetting) -> DeviceResult<()> {
        let switch = |on| if on { "enabled" } else { "disabled" };
        let (what, value) = match setting {
            DeviceSetting::Appearance(value) => ("appearance", value.as_str()),
            DeviceSetting::ContentSize(value) => ("content_size", value.as_str()),
            DeviceSetting::IncreaseContrast(on) => ("increase_contrast", switch(on)),
            DeviceSetting::ReduceMotion(on) => ("reduce_motion", switch(on)),
            DeviceSetting::ReduceTransparency(on) => ("reduce_transparency", switch(on)),
            DeviceSetting::ShowBorders(on) => return self.show_button_shapes(on).await,
            DeviceSetting::SlowAnimations(on) => return self.slow_animations(on).await,
            other => {
                return Err(DeviceError::Unsupported(format!(
                    "changing {} on a simulator on Linux",
                    other.key().tool_name().replace('_', " ")
                )));
            }
        };
        self.run(&["ui", what, value], 60).await
    }

    async fn show_button_shapes(&self, on: bool) -> DeviceResult<()> {
        let value = if on { "true" } else { "false" };
        let write = [
            "defaults",
            "write",
            ACCESSIBILITY,
            BUTTON_SHAPES,
            "-bool",
            value,
        ];
        self.inside(&write, 30).await?;
        // What Settings posts: the first empties a cache, apps listen to the second.
        let told = [
            "notifyutil",
            "-p",
            "com.apple.accessibility.cache.button.shapes.enabled",
            "-p",
            "com.apple.accessibility.button.shapes",
        ];
        self.inside(&told, 30).await.map(drop)
    }

    /// The state counts when the notification arrives, so it is set and then posted.
    pub(crate) async fn slow_animations(&self, on: bool) -> DeviceResult<()> {
        let state = if on { "1" } else { "0" };
        let set = [
            "notifyutil",
            "-s",
            SLOW_ANIMATIONS,
            state,
            "-p",
            SLOW_ANIMATIONS,
        ];
        self.inside(&set, 30).await.map(drop)
    }

    // MARK: Location

    pub(crate) async fn go_to(&self, location: Option<GeoLocation>) -> DeviceResult<()> {
        let mut place = self.place.lock().await;
        match location {
            Some(at) => self.run(&["location", "set", &coordinates(at)], 30).await?,
            None => self.run(&["location", "clear"], 30).await?,
        }
        *place = location;
        Ok(())
    }

    pub(crate) async fn follow(&self, route: &[GeoLocation], speed: f64) -> DeviceResult<()> {
        let mut place = self.place.lock().await;
        let speed = format!("--speed={speed}");
        let points: Vec<String> = route.iter().copied().map(coordinates).collect();
        let mut args = vec!["location", "start", &speed];
        args.extend(points.iter().map(String::as_str));
        self.run(&args, 30).await?;
        *place = route.first().copied();
        Ok(())
    }

    // MARK: App actions

    pub(crate) async fn push(&self, payload: &[u8], app: &str) -> DeviceResult<()> {
        let folder = self.temporary()?;
        let file = folder.path().join("payload.json");
        std::fs::write(&file, payload).map_err(|_| failure("Could not save the notification."))?;
        self.run(&["push", app, path_text(&file)?], 60).await
    }

    pub(crate) async fn status_bar(&self, bar: Option<&StatusBarOverride>) -> DeviceResult<()> {
        let Some(bar) = bar else {
            return self.run(&["status_bar", "clear"], 30).await;
        };
        let number = |value: Option<u8>| value.map(|value| value.to_string());
        let parts = [
            ("time", bar.time.clone()),
            (
                "dataNetwork",
                bar.data_network.map(|value| value.as_str().into()),
            ),
            ("wifiMode", bar.wifi_mode.map(|value| value.as_str().into())),
            ("wifiBars", number(bar.wifi_bars)),
            (
                "cellularMode",
                bar.cellular_mode.map(|value| value.as_str().into()),
            ),
            ("cellularBars", number(bar.cellular_bars)),
            ("operatorName", bar.operator_name.clone()),
            (
                "batteryState",
                bar.battery_state.map(|value| value.as_str().into()),
            ),
            ("batteryLevel", number(bar.battery_level)),
        ];
        let parts: Vec<String> = parts
            .into_iter()
            .filter_map(|(name, value)| Some(format!("--{name}={}", value?)))
            .collect();
        let mut args = vec!["status_bar", "override"];
        args.extend(parts.iter().map(String::as_str));
        self.run(&args, 30).await
    }

    pub(crate) async fn add_media(&self, paths: &[String]) -> DeviceResult<()> {
        if let Some(path) = paths.iter().find(|path| !Path::new(path).is_file()) {
            return Err(DeviceError::OperationFailed(format!("No file at {path}.")));
        }
        let mut args = vec!["addmedia"];
        args.extend(paths.iter().map(String::as_str));
        self.run(&args, 180).await
    }

    pub(crate) async fn launch(
        &self,
        app: &str,
        options: &tether_core::model::AppLaunchOptions,
    ) -> DeviceResult<Option<i32>> {
        let environment: Vec<String> = options
            .environment
            .iter()
            .map(|(name, value)| format!("--env={name}={value}"))
            .collect();
        let mut args = vec!["launch"];
        if options.terminate_running {
            args.push("--terminate-running-process");
        }
        args.extend(environment.iter().map(String::as_str));
        args.push(app);
        args.extend(options.arguments.iter().map(String::as_str));
        // "com.example.app: 1234"
        let answer = self.text(&args, 90).await?;
        Ok(answer
            .rsplit_once(": ")
            .and_then(|(_, process)| process.trim().parse().ok()))
    }

    pub(crate) async fn running_apps(&self) -> DeviceResult<Vec<String>> {
        #[derive(Deserialize)]
        struct State {
            apps: Vec<Running>,
        }
        #[derive(Deserialize)]
        struct Running {
            bundle_id: String,
        }
        let bytes = self.read(&["app-state", "--json"], 30).await?;
        let state: State = serde_json::from_slice(&bytes)
            .map_err(|_| failure("x86sim did not say which apps run."))?;
        Ok(state.apps.into_iter().map(|app| app.bundle_id).collect())
    }

    // MARK: Clipboard

    pub(crate) async fn clipboard(&self) -> DeviceResult<String> {
        let bytes = self.read(&["pbpaste"], 30).await?;
        String::from_utf8(bytes).map_err(|_| failure("The simulator's clipboard is not text."))
    }

    pub(crate) async fn set_clipboard(&self, text: &str) -> DeviceResult<()> {
        let mut file = self.launcher.capture()?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.rewind())
            .map_err(|_| failure("Could not pass the text on."))?;
        self.execute(&["pbcopy"], 30, file.into()).await.map(drop)
    }

    /// Runs `copy`, which presses the keys, and returns what it put on the clipboard. The
    /// clipboard holds a mark meanwhile, so that what was there before is never taken for it.
    pub(crate) async fn copied(
        &self,
        copy: impl Future<Output = DeviceResult<()>>,
    ) -> DeviceResult<Option<String>> {
        let before = self.clipboard().await?;
        let mark = format!("tether-{}", uuid::Uuid::new_v4());
        self.set_clipboard(&mark).await?;
        let copied = async {
            copy.await?;
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let now = self.clipboard().await?;
                if now != mark {
                    return Ok(Some(now).filter(|text| !text.is_empty()));
                }
            }
            Ok(None)
        };
        let copied = copied.await;
        if !matches!(copied, Ok(Some(_))) {
            self.set_clipboard(&before).await?;
        }
        copied
    }

    // MARK: Language and region

    pub(crate) async fn locale(&self) -> DeviceResult<DeviceLocale> {
        let (languages, region) = self.languages().await?;
        let language = languages.first().and_then(|tag| reported(tag));
        let region = reported(region.split('@').next().unwrap_or_default());
        let name = language.as_ref().or(region.as_ref());
        let Some(name) = name.map(|locale| locale.language.clone()) else {
            return Err(failure(
                "The simulator does not say which language it uses.",
            ));
        };
        let region = region.and_then(|locale| locale.region);
        Ok(DeviceLocale::new(
            name,
            region.or(language.and_then(|locale| locale.region)),
        ))
    }

    /// The languages in order, and the locale.
    async fn languages(&self) -> DeviceResult<(Vec<String>, String)> {
        let answer = self.text(&["locale"], 30).await?;
        let line = |name: &str| {
            let found = answer.lines().find_map(|line| line.strip_prefix(name));
            found.unwrap_or_default().trim().to_owned()
        };
        let languages = line("languages:")
            .split(',')
            .filter(|language| !language.is_empty())
            .map(str::to_owned)
            .collect();
        Ok((languages, line("locale:")))
    }

    pub(crate) async fn set_locale(&self, locale: &DeviceLocale) -> DeviceResult<LocaleChange> {
        let (tag, identifier) = (locale.language_tag(), locale.identifier());
        let change = ["locale", "--language", &tag, "--locale", &identifier];
        // The launcher waits for the home screen to come back.
        self.run(&change, 180).await?;
        Ok(LocaleChange {
            restarted: vec!["the home screen".into()],
            running_apps_follow: false,
        })
    }

    // MARK: Device controls

    pub(crate) async fn utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        let DeviceUtility::Setting {
            action,
            value,
            bundle_id,
        } = request
        else {
            return Err(DeviceError::Unsupported("this device control".into()));
        };
        let value = value.as_deref();
        if bundle_id.is_some() && action != "clear_app" {
            return Err(DeviceError::OperationFailed(format!(
                "{action} cannot be limited to one app."
            )));
        }
        match action.as_str() {
            "face_id" => self.biometric("face", "Face ID", value).await,
            "touch_id" => self.biometric("touch", "Touch ID", value).await,
            "biometric_enrolled" => {
                let enrolled = self.notification_state(ENROLLMENT).await?;
                Ok(enrolled.to_string())
            }
            "timezone" => self.set_time_zone(value).await,
            "timezone_read" => {
                // "Europe/Paris (this device's)", or the host's when the phone has none of its own.
                let answer = self.text(&["timezone"], 30).await?;
                let own = answer.strip_suffix(" (this device's)");
                Ok(own.unwrap_or_default().to_owned())
            }
            "clear_app" => {
                let app = bundle_id.as_deref();
                let app = app.ok_or_else(|| failure("Say which app, by its bundle identifier."))?;
                self.clear_app(app).await?;
                Ok(format!(
                    "Cleared {app}'s data container. The app is still installed. Keychain items \
                     and shared app groups are unchanged."
                ))
            }
            other => Err(DeviceError::Unsupported(format!(
                "{other} on a simulator on Linux"
            ))),
        }
    }

    async fn biometric(
        &self,
        sensor: &str,
        name: &str,
        value: Option<&str>,
    ) -> DeviceResult<String> {
        let (action, done) = match value {
            Some("enroll") => ("enroll", format!("{name} is now enrolled.")),
            Some("unenroll") => ("unenroll", format!("{name} is now unenrolled.")),
            Some("match") => (
                "match",
                format!("Sent a {name} match event to the simulator."),
            ),
            Some("nonmatch") => (
                "nomatch",
                format!("Sent a {name} nonmatch event to the simulator."),
            ),
            _ => {
                return Err(DeviceError::OperationFailed(format!(
                    "Choose enroll, unenroll, match or nonmatch for {name}."
                )));
            }
        };
        self.run(&["biometric", action, sensor], 30).await?;
        Ok(done)
    }

    async fn set_time_zone(&self, value: Option<&str>) -> DeviceResult<String> {
        let plain = |zone: &&str| {
            !zone.is_empty()
                && zone.len() <= 128
                && !zone.starts_with(['-', '/'])
                && zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_+-/".contains(&b))
        };
        let zone = value.filter(plain).ok_or_else(|| {
            failure("Provide an IANA time zone such as Asia/Singapore, or reset.")
        })?;
        let wanted = if zone == "reset" { "host" } else { zone };
        self.run(&["timezone", wanted], 30).await?;
        Ok(if zone == "reset" {
            "The simulator follows this computer's time zone once it starts again.".into()
        } else {
            format!("The simulator uses {zone} once it starts again.")
        })
    }
}

/// Runs a launcher command. One that fails answers in the launcher's own words.
async fn execute(
    launcher: &Launcher,
    command: &[&str],
    seconds: u64,
    input: Stdio,
) -> DeviceResult<File> {
    let errors = launcher.capture()?;
    let (status, output) = launcher
        .execute(command, seconds, None, Some(&errors), input)
        .await?;
    if status.success() {
        return Ok(output);
    }
    let said = tail(errors, MAX_COMPLAINT)?;
    Err(match complaint(&String::from_utf8_lossy(&said)) {
        Some(reason) => DeviceError::OperationFailed(reason),
        None => refused(command, status),
    })
}

/// Runs a launcher command about no phone in particular and returns what it printed.
pub(crate) async fn ask(
    launcher: &Launcher,
    command: &[&str],
    seconds: u64,
) -> DeviceResult<String> {
    let output = execute(launcher, command, seconds, Stdio::null()).await?;
    let bytes = tail(output, MAX_TAIL)?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// A language or a locale as the phone writes it: `vi`, `en-VN`, `zh-Hans-CN` or `fr_FR`.
fn reported(text: &str) -> Option<DeviceLocale> {
    use tether_core::locale::{parse_language, parse_region};
    let text = text.replace('_', "-");
    if let Some((language, region)) = text.rsplit_once('-')
        && let (Ok(language), Ok(region)) = (parse_language(language), parse_region(region))
    {
        return Some(DeviceLocale::new(language, Some(region)));
    }
    Some(DeviceLocale::new(parse_language(&text).ok()?, None))
}

fn coordinates(at: GeoLocation) -> String {
    format!("{},{}", at.latitude, at.longitude)
}

/// This machine's `path` as a program inside the phone names it.
pub(crate) fn from_inside(path: &Path) -> DeviceResult<String> {
    Ok(format!("{OUTSIDE}{}", path_text(path)?))
}

/// The last `limit` bytes of a file.
fn tail(mut file: File, limit: u64) -> DeviceResult<Vec<u8>> {
    let mut bytes = Vec::new();
    file.seek(SeekFrom::End(0))
        .and_then(|end| file.seek(SeekFrom::Start(end.saturating_sub(limit))))
        .and_then(|_| file.take(limit).read_to_end(&mut bytes))
        .map_err(|_| unreadable())?;
    Ok(bytes)
}

/// Why a command failed, in the launcher's own words: its last line, without its name in front.
fn complaint(said: &str) -> Option<String> {
    let line = said.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    let line = match line
        .strip_prefix("x86sim")
        .map(|rest| rest.split_once(": "))
    {
        Some(Some((command, reason))) if command.len() < 40 => reason,
        _ => line,
    };
    let clean: String = line.chars().filter(|c| !c.is_control()).collect();
    let mut reason: String = clean.chars().take(MAX_REASON).collect();
    if reason.len() < clean.len() {
        reason.push('…');
    }
    (!reason.is_empty()).then_some(reason)
}

/// A property list value as Tether writes preferences in JSON (`tether_core::user_defaults`).
pub(crate) fn json(value: &plist::Value) -> Option<Value> {
    use base64::Engine as _;
    use tether_core::user_defaults::{DATA_TAG, DATE_TAG};
    Some(match value {
        plist::Value::Array(items) => items.iter().filter_map(json).collect(),
        plist::Value::Dictionary(entries) => Value::Object(
            entries
                .iter()
                .filter_map(|(key, value)| Some((key.clone(), json(value)?)))
                .collect::<Map<_, _>>(),
        ),
        plist::Value::Boolean(value) => (*value).into(),
        plist::Value::Data(data) => {
            serde_json::json!({ DATA_TAG: base64::engine::general_purpose::STANDARD.encode(data) })
        }
        plist::Value::Date(date) => serde_json::json!({ DATE_TAG: date.to_xml_format() }),
        plist::Value::Real(value) => serde_json::Number::from_f64(*value)?.into(),
        plist::Value::Integer(value) => match (value.as_signed(), value.as_unsigned()) {
            (Some(value), _) => value.into(),
            (None, Some(value)) => value.into(),
            (None, None) => return None,
        },
        plist::Value::String(text) => text.clone().into(),
        _ => return None,
    })
}

/// The other way round.
pub(crate) fn property(value: &Value) -> DeviceResult<plist::Value> {
    use base64::Engine as _;
    use tether_core::user_defaults::{DATA_TAG, DATE_TAG};
    let wrong = || failure("This value cannot be saved as a preference.");
    Ok(match value {
        Value::Null => return Err(wrong()),
        Value::Bool(value) => (*value).into(),
        Value::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(value), _, _) => value.into(),
            (_, Some(value), _) => value.into(),
            (_, _, Some(value)) => value.into(),
            _ => return Err(wrong()),
        },
        Value::String(text) => text.clone().into(),
        Value::Array(items) => {
            plist::Value::Array(items.iter().map(property).collect::<DeviceResult<_>>()?)
        }
        Value::Object(entries) => {
            if let Some(Value::String(date)) = entries.get(DATE_TAG) {
                return plist::Date::from_xml_format(date)
                    .map(plist::Value::Date)
                    .map_err(|_| wrong());
            }
            if let Some(Value::String(data)) = entries.get(DATA_TAG) {
                return base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map(plist::Value::Data)
                    .map_err(|_| wrong());
            }
            let entries = entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), property(value)?)));
            plist::Value::Dictionary(entries.collect::<DeviceResult<_>>()?)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_command_explains_itself_in_one_line() {
        let said = "warning\nx86sim privacy: unknown service \u{1b}[1mnfc\n\n";
        assert_eq!(complaint(said).unwrap(), "unknown service [1mnfc");
        assert_eq!(complaint("no colon here").unwrap(), "no colon here");
        assert_eq!(complaint(" \n"), None);
        let long = complaint(&"é".repeat(900)).unwrap();
        assert_eq!(long.chars().count(), MAX_REASON + 1);
    }

    #[test]
    fn a_phone_names_its_language_in_its_own_spelling() {
        let of = |language: &str, region: Option<&str>| {
            Some(DeviceLocale::new(language, region.map(str::to_owned)))
        };
        assert_eq!(reported("en-VN"), of("en", Some("VN")));
        assert_eq!(reported("fr_FR"), of("fr", Some("FR")));
        assert_eq!(reported("zh-Hans-CN"), of("zh-Hans", Some("CN")));
        assert_eq!(reported("zh-Hans"), of("zh-Hans", None));
        assert_eq!(reported("vi"), of("vi", None));
        assert_eq!(reported(""), None);
    }

    #[test]
    fn preferences_keep_their_types() {
        let value = serde_json::json!({
            "on": true, "count": 3, "ratio": 0.5, "name": "Lakeside", "list": [1, "two"],
            "when": {"$date": "2024-05-06T07:08:09Z"}, "raw": {"$data": "AAEC"},
        });
        assert_eq!(json(&property(&value).unwrap()).unwrap(), value);
        assert!(property(&Value::Null).is_err());
        assert!(property(&serde_json::json!({"$data": "%%"})).is_err());
    }
}
