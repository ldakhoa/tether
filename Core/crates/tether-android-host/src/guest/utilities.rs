//! The time zone, the radios and a memory warning. Some of Android's commands succeed even when
//! the service behind them ignored them, so each change is read back.

use std::time::Duration;

use tether_core::device::{DeviceSession, pause};
use tether_core::model::{DeviceError, DeviceResult, DeviceUtility};

use crate::parse::shell_quoted;
use crate::reader::check;
use crate::session::AndroidSession;

const LIMIT: Duration = Duration::from_secs(15);
const NO_SETTING: &str = "Could not read Android’s automatic time zone setting.";
/// How often, and how far apart, a radio is asked whether it followed.
const TRIES: u32 = 12;
const BETWEEN: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Radio {
    Wifi,
    Bluetooth,
    Airplane,
    MobileData,
}

impl Radio {
    fn from_action(action: &str) -> Option<Self> {
        Some(match action {
            "wifi" => Self::Wifi,
            "bluetooth" => Self::Bluetooth,
            "airplane" => Self::Airplane,
            "mobile_data" => Self::MobileData,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Airplane => "Airplane mode",
            Self::MobileData => "Mobile data",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Wifi => "svc wifi",
            Self::Bluetooth => "svc bluetooth",
            Self::Airplane => "cmd connectivity airplane-mode",
            Self::MobileData => "svc data",
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Self::Wifi => "wifi_on",
            Self::Bluetooth => "bluetooth_on",
            Self::Airplane => "airplane_mode_on",
            Self::MobileData => "mobile_data",
        }
    }

    fn is_on(self, state: &str) -> Option<bool> {
        match (state, self) {
            ("0", _) => Some(false),
            ("1", _) => Some(true),
            // Wi-Fi can be turned on again in airplane mode. Android saves that as 2, and Wi-Fi
            // that airplane mode turned off as 3.
            ("2", Self::Wifi) => Some(true),
            ("3", Self::Wifi) => Some(false),
            _ => None,
        }
    }
}

/// Whether `zone` has the shape of an IANA time zone's name.
fn is_zone(zone: &str) -> bool {
    zone.len() <= 128
        && zone.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'+' | b'-'))
        })
}

impl AndroidSession {
    pub(crate) async fn utility(&self, request: &DeviceUtility) -> DeviceResult<String> {
        let DeviceUtility::Setting { action, value, .. } = request else {
            return Err(DeviceError::Unsupported(
                match request {
                    DeviceUtility::Media { .. } => "a simulated camera on Android",
                    _ => "Split View on Android",
                }
                .into(),
            ));
        };
        match action.as_str() {
            "timezone" => self.set_time_zone(value.as_deref()).await,
            "timezone_read" => self.time_zone().await,
            action => {
                let radio = Radio::from_action(action).ok_or_else(|| {
                    DeviceError::Unsupported(format!("the Android action {action}"))
                })?;
                match value.as_deref() {
                    Some("on") => self.switch(radio, true).await,
                    Some("off") => self.switch(radio, false).await,
                    _ => Err(DeviceError::OperationFailed(format!(
                        "Choose on or off for {}.",
                        radio.name()
                    ))),
                }
            }
        }
    }

    async fn switch(&self, radio: Radio, on: bool) -> DeviceResult<String> {
        let verb = if on { "enable" } else { "disable" };
        self.execute(
            &format!("{} {verb}", radio.command()),
            &format!("changing {}", radio.name()),
        )
        .await?;
        let mut key = radio.setting().to_owned();
        // With several SIMs, the setting for mobile data is stored for each.
        if radio == Radio::MobileData
            && let Ok(sim) = self.global("multi_sim_data_call").await?.parse::<u32>()
        {
            let of_sim = format!("{key}{sim}");
            if self.global(&of_sim).await? != "null" {
                key = of_sim;
            }
        }
        let word = if on { "on" } else { "off" };
        for attempt in 0..TRIES {
            if attempt > 0 {
                pause(BETWEEN).await?;
            }
            let state = self.global(&key).await?;
            if radio.is_on(&state) == Some(on) {
                return Ok(format!("{} is {word}.", radio.name()));
            }
            if state == "null" {
                return Err(DeviceError::Unsupported(format!(
                    "reading the {} setting",
                    radio.name()
                )));
            }
        }
        Err(DeviceError::OperationFailed(format!(
            "Android did not confirm that {} is {word}.",
            radio.name()
        )))
    }

    async fn set_time_zone(&self, zone: Option<&str>) -> DeviceResult<String> {
        if zone == Some("reset") {
            self.set_automatic_time_zone(true).await?;
            return Ok("Automatic time zone detection is on.".into());
        }
        let zone = zone.filter(|zone| is_zone(zone)).ok_or_else(|| {
            DeviceError::OperationFailed(
                "Give an IANA time zone such as Asia/Singapore, or reset.".into(),
            )
        })?;
        let automatic = self.global("auto_time_zone").await?;
        if !matches!(automatic.as_str(), "0" | "1" | "null") {
            return Err(DeviceError::OperationFailed(NO_SETTING.into()));
        }
        let before = self.current_zone().await?;
        let result = self.put_time_zone(zone, automatic != "0").await;
        if let Err(error) = result {
            // An unknown name sets GMT, and an old Android may lack the command. Leave both as
            // they were; the reason to tell is the first failure.
            if is_zone(&before) {
                let command = format!("cmd alarm set-timezone {}", shell_quoted(&before));
                let _ = self.execute(&command, "restoring the time zone").await;
            }
            match automatic.as_str() {
                "1" => self.set_automatic_time_zone(true).await?,
                "null" => {
                    self.execute(
                        "settings delete global auto_time_zone",
                        "restoring automatic time zone detection",
                    )
                    .await?;
                }
                _ => {}
            }
            return Err(error);
        }
        Ok(format!(
            "The time zone is {zone}. Automatic time zone detection is off."
        ))
    }

    async fn put_time_zone(&self, zone: &str, automatic: bool) -> DeviceResult<()> {
        if automatic {
            self.set_automatic_time_zone(false).await?;
        }
        self.execute(
            &format!("cmd alarm set-timezone {}", shell_quoted(zone)),
            "setting the time zone",
        )
        .await?;
        if self.current_zone().await? == zone {
            return Ok(());
        }
        Err(DeviceError::OperationFailed(format!(
            "Android did not confirm the time zone {zone}. Give an IANA time zone such as Asia/Singapore."
        )))
    }

    async fn current_zone(&self) -> DeviceResult<String> {
        self.execute("getprop persist.sys.timezone", "reading the time zone")
            .await
    }

    /// The zone someone chose, or nothing while Android finds it out by itself: what a caller
    /// gives back to `timezone` later, with `reset` for nothing.
    async fn time_zone(&self) -> DeviceResult<String> {
        match self.global("auto_time_zone").await?.as_str() {
            "1" => Ok(String::new()),
            "0" | "null" => {
                let zone = self.current_zone().await?;
                if zone.is_empty() {
                    return Err(DeviceError::OperationFailed(
                        "Android does not say which time zone it uses.".into(),
                    ));
                }
                Ok(zone)
            }
            _ => Err(DeviceError::OperationFailed(NO_SETTING.into())),
        }
    }

    async fn set_automatic_time_zone(&self, on: bool) -> DeviceResult<()> {
        let flag = if on { "1" } else { "0" };
        self.execute(
            &format!("settings put global auto_time_zone {flag}"),
            "changing automatic time zone detection",
        )
        .await?;
        if self.global("auto_time_zone").await? == flag {
            return Ok(());
        }
        Err(DeviceError::OperationFailed(
            "Android did not confirm the automatic time zone setting.".into(),
        ))
    }

    async fn global(&self, key: &str) -> DeviceResult<String> {
        self.execute(
            &format!("settings get global {key}"),
            &format!("reading {key}"),
        )
        .await
    }

    /// Runs a command that may fail with status 0 and a sentence.
    async fn execute(&self, command: &str, operation: &str) -> DeviceResult<String> {
        const FAILURES: [&str; 7] = [
            "exception",
            "failed",
            "usage:",
            "unknown command",
            "error:",
            "permission denied",
            "not supported",
        ];
        let result = self.shell(command, LIMIT).await?;
        let output = result.output().trim().to_owned();
        let said = output.to_lowercase();
        if result.succeeded()
            && result.error_text().trim().is_empty()
            && !FAILURES.iter().any(|failure| said.contains(failure))
        {
            return Ok(output);
        }
        Err(DeviceError::OperationFailed(format!(
            "Failed {operation}: {}",
            result.failure_message()
        )))
    }

    /// Tells the app in front that memory is about to run out.
    pub(crate) async fn warn_of_low_memory(&self) -> DeviceResult<()> {
        let app = self.foreground_app().await?.ok_or_else(|| {
            DeviceError::OperationFailed("There is no app in front to warn.".into())
        })?;
        check(
            self.adb(),
            self.serial(),
            &format!(
                "am send-trim-memory {} RUNNING_CRITICAL",
                shell_quoted(&app.bundle_id)
            ),
            LIMIT,
            "sending a memory warning",
        )
        .await
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::fake_adb::{FakeAdb, Reply};
    use crate::session::tests::session_with;

    type Settings = Arc<Mutex<BTreeMap<String, String>>>;

    /// A device that keeps its global settings, and knows two time zones.
    async fn device(settings: &[(&str, &str)]) -> (AndroidSession, FakeAdb, Settings) {
        let kept: Settings = Arc::new(Mutex::new(
            settings
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        ));
        let held = kept.clone();
        let answer = move |command: &str| {
            let mut kept = held.lock().unwrap();
            let words: Vec<&str> = command.split(' ').collect();
            match words[..] {
                ["settings", "get", "global", key] => {
                    Reply::ok(kept.get(key).cloned().unwrap_or("null".into()) + "\n")
                }
                ["settings", "put", "global", key, value] => {
                    kept.insert(key.into(), value.into());
                    Reply::ok("")
                }
                ["settings", "delete", "global", key] => {
                    kept.remove(key);
                    Reply::ok("Deleted 1 rows\n")
                }
                ["cmd", "alarm", "set-timezone", zone] => {
                    let zone = zone.trim_matches('\'');
                    let known = ["Asia/Singapore", "Europe/Paris"].contains(&zone);
                    let zone = if known { zone } else { "GMT" };
                    kept.insert("zone".into(), zone.into());
                    Reply::ok("")
                }
                ["getprop", "persist.sys.timezone"] => {
                    Reply::ok(kept.get("zone").cloned().unwrap_or_default() + "\n")
                }
                ["svc", "wifi", verb] => {
                    let value = if verb == "enable" { "2" } else { "0" };
                    kept.insert("wifi_on".into(), value.into());
                    Reply::ok("")
                }
                ["svc", "data", "disable"] => {
                    kept.insert("mobile_data1".into(), "0".into());
                    Reply::ok("")
                }
                ["svc", "bluetooth", _] => Reply::ok("Error: no such service"),
                ["cmd", "connectivity", "airplane-mode", _] => Reply::ok(""),
                _ => Reply::failed("no such command", 127),
            }
        };
        let (session, adb) = session_with(answer, None, None).await;
        (session, adb, kept)
    }

    async fn run(session: &AndroidSession, action: &str, value: Option<&str>) -> String {
        let request = DeviceUtility::Setting {
            action: action.into(),
            value: value.map(str::to_owned),
            bundle_id: None,
        };
        match session.device_utility(&request).await {
            Ok(text) => text,
            Err(error) => format!("! {error}"),
        }
    }

    #[tokio::test]
    async fn sets_a_time_zone_and_gives_it_back() {
        let (session, _adb, kept) = device(&[("auto_time_zone", "1"), ("zone", "GMT")]).await;
        assert_eq!(run(&session, "timezone_read", None).await, "");
        assert_eq!(
            run(&session, "timezone", Some("Asia/Singapore")).await,
            "The time zone is Asia/Singapore. Automatic time zone detection is off."
        );
        assert_eq!(run(&session, "timezone_read", None).await, "Asia/Singapore");
        assert_eq!(
            run(&session, "timezone", Some("reset")).await,
            "Automatic time zone detection is on."
        );
        assert_eq!(kept.lock().unwrap()["auto_time_zone"], "1");
    }

    #[tokio::test]
    async fn a_zone_android_does_not_know_changes_nothing() {
        for automatic in [Some("1"), Some("0"), None] {
            let mut settings = vec![("zone", "Europe/Paris")];
            settings.extend(automatic.map(|value| ("auto_time_zone", value)));
            let (session, adb, kept) = device(&settings).await;
            let before = kept.lock().unwrap().clone();
            let said = run(&session, "timezone", Some("Lake/Side")).await;
            assert!(said.starts_with("! Android did not confirm"), "{said}");
            assert_eq!(*kept.lock().unwrap(), before);
            let count = adb.commands().len();
            for bad in ["Asia/Singapore'; reboot", "", "Asia//Tokyo"] {
                let said = run(&session, "timezone", Some(bad)).await;
                assert_eq!(
                    said,
                    "! Give an IANA time zone such as Asia/Singapore, or reset."
                );
            }
            assert_eq!(adb.commands().len(), count);
        }
    }

    #[tokio::test]
    async fn switches_a_radio_and_reads_it_back() {
        let (session, _adb, _) = device(&[
            ("wifi_on", "1"),
            ("multi_sim_data_call", "1"),
            ("mobile_data", "1"),
            ("mobile_data1", "1"),
            ("bluetooth_on", "1"),
        ])
        .await;
        assert_eq!(run(&session, "wifi", Some("off")).await, "Wi-Fi is off.");
        assert_eq!(run(&session, "wifi", Some("on")).await, "Wi-Fi is on.");
        assert_eq!(
            run(&session, "mobile_data", Some("off")).await,
            "Mobile data is off."
        );
        assert_eq!(
            run(&session, "bluetooth", Some("off")).await,
            "! Failed changing Bluetooth: Error: no such service"
        );
        assert_eq!(
            run(&session, "airplane", Some("on")).await,
            "! This device does not support reading the Airplane mode setting."
        );
        assert_eq!(
            run(&session, "wifi", None).await,
            "! Choose on or off for Wi-Fi."
        );
        assert_eq!(
            run(&session, "contacts_list", None).await,
            "! This device does not support the Android action contacts_list."
        );
    }

    #[tokio::test]
    async fn warns_the_app_in_front_of_low_memory() {
        let (session, adb) = session_with(
            |command| {
                if command.starts_with("am send-trim-memory") {
                    Reply::ok("")
                } else {
                    Reply::ok(
                        "  mCurrentFocus=Window{1a2b u0 com.example.lakeside/com.example.lakeside.Main}\n",
                    )
                }
            },
            None,
            None,
        )
        .await;
        session.simulate_memory_warning().await.unwrap();
        assert!(adb.saw("am send-trim-memory 'com.example.lakeside' RUNNING_CRITICAL"));
    }
}
