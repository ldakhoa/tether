//! Tether's own settings and its diagnostics, for `get_tether_settings`, `set_tether_setting` and
//! `export_diagnostics`.
//!
//! The app implements [`AppHost`] over the models Settings uses, so a change reaches the running
//! app at once, as if the person made it there. What an agent may change is decided here, in one
//! table: [`SETTABLE`] lists the harmless settings, [`PROTECTED`] names the ones that are never
//! an agent's to change (safety, automation, remote access, updates and the like) and the pane
//! where the person changes each. The app refuses anything outside the table again, so a mistake
//! on either side cannot open a setting that must stay closed.
//!
//! A host offers the settings of [`SETTABLE`] that mean something to it: the ones
//! [`AppHost::read_settings`] returns. The app offers all of them; the standalone host
//! (`tether-daemon`), which has no window, offers only the ones that change what it does itself.
//! A setting a host does not offer is neither listed nor changed there.
//!
//! The standalone host also sets up control of a real iPhone or iPad here
//! ([`AppHost::offers_device_control`]), for `set_up_device_control` and `remove_device_control`
//! (`tools::device_control`); the app does that from its window.

use async_trait::async_trait;
use serde_json::{Value, json};

/// The values a setting accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    /// `true` or `false`.
    Toggle,
    /// One of these words.
    Choice(&'static [&'static str]),
}

/// A setting an agent may read and change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSpec {
    /// The name agents use: lowercase words joined by underscores.
    pub key: &'static str,
    /// What Settings calls it; shown in the question to the person.
    pub title: &'static str,
    /// The pane of the Mac app's Settings window that holds it: `General`, `Appearance`,
    /// `Simulators`, `Capture` or `Agents`. A host without that window (the browser page) groups
    /// its settings the same way.
    pub pane: &'static str,
    /// One short line on what it does.
    pub line: &'static str,
    pub kind: SettingKind,
    /// The value a fresh install has.
    pub default: &'static str,
}

/// The settings agents may change, in the order `get_tether_settings` lists them. Each is
/// harmless: it changes how Tether looks or captures, is undone by setting it back, and affects
/// nothing on a device.
pub const SETTABLE: [SettingSpec; 10] = [
    SettingSpec {
        key: "appearance",
        title: "Appearance",
        pane: "Appearance",
        line: "Match the system, or always light or dark.",
        kind: SettingKind::Choice(&["system", "light", "dark"]),
        default: "system",
    },
    SettingSpec {
        key: "play_sound_for_requests",
        title: "Play a Sound",
        pane: "Agents",
        line: "A short sound when an agent needs the person and Tether is in the background.",
        kind: SettingKind::Toggle,
        default: "true",
    },
    SettingSpec {
        key: "slim_simulators",
        title: "Slim Simulators",
        pane: "Simulators",
        line: "Start simulators without optional background services, so they start faster and use less memory.",
        kind: SettingKind::Toggle,
        default: "true",
    },
    SettingSpec {
        key: "show_in_menu_bar",
        title: "Show Tether in the Menu Bar",
        pane: "General",
        line: "An item in the menu bar with server status and devices; Tether keeps running when its windows close.",
        kind: SettingKind::Toggle,
        default: "false",
    },
    SettingSpec {
        key: "show_device_frame",
        title: "Show Device Frame",
        pane: "General",
        line: "Draw the device around its screen in the mirror.",
        kind: SettingKind::Toggle,
        default: "true",
    },
    SettingSpec {
        key: "show_touches",
        title: "Show Touches",
        pane: "General",
        line: "Show a dot in the mirror where touches land.",
        kind: SettingKind::Toggle,
        default: "true",
    },
    SettingSpec {
        key: "copy_screenshots_to_clipboard",
        title: "Copy Screenshots to Clipboard",
        pane: "Capture",
        line: "Saving a screenshot from Tether's window also puts it on the clipboard.",
        kind: SettingKind::Toggle,
        default: "true",
    },
    SettingSpec {
        key: "screenshots_include_frame",
        title: "Draw the Device Around Screenshots",
        pane: "Capture",
        line: "Screenshots saved from Tether's window include the phone or tablet around the screen.",
        kind: SettingKind::Toggle,
        default: "false",
    },
    SettingSpec {
        key: "recording_format",
        title: "Recording Format",
        pane: "Capture",
        line: "The movie format recordings are saved in.",
        kind: SettingKind::Choice(&["mp4", "mov"]),
        default: "mp4",
    },
    SettingSpec {
        key: "recordings_include_frame",
        title: "Draw the Device Around Recordings",
        pane: "Capture",
        line: "Recordings include the phone or tablet around the screen.",
        kind: SettingKind::Toggle,
        default: "false",
    },
];

/// A setting only the person changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtectedSetting {
    pub key: &'static str,
    pub title: &'static str,
    /// Where the person changes it, as Settings names it.
    pub pane: &'static str,
}

/// Settings agents never change, and where the person does. The first block is the ones that
/// guard the person, their devices or their Mac; the rest are real settings that are simply not
/// on the allowlist (they run commands, choose folders or stop things).
pub const PROTECTED: [ProtectedSetting; 18] = [
    ProtectedSetting {
        key: "mcp_server",
        title: "Enable MCP Server",
        pane: "Settings ▸ Agents",
    },
    ProtectedSetting {
        key: "ask_before_risky_actions",
        title: "Ask Before Risky Actions",
        pane: "Settings ▸ Agents ▸ Safety",
    },
    ProtectedSetting {
        key: "always_allowed_actions",
        title: "Always Allowed",
        pane: "Settings ▸ Agents ▸ Safety",
    },
    ProtectedSetting {
        key: "automation_mode",
        title: "When a Device Is Locked",
        pane: "Settings ▸ Automation",
    },
    ProtectedSetting {
        key: "saved_passcodes",
        title: "Saved Passcodes",
        pane: "Settings ▸ Automation",
    },
    ProtectedSetting {
        key: "remote_control",
        title: "Allow Remote Control",
        pane: "Settings ▸ Remote",
    },
    ProtectedSetting {
        key: "paired_devices",
        title: "Paired Devices",
        pane: "Settings ▸ Remote",
    },
    ProtectedSetting {
        key: "open_at_login",
        title: "Open at Login",
        pane: "Settings ▸ General",
    },
    ProtectedSetting {
        key: "command_line_tool",
        title: "Command-Line Tool",
        pane: "Settings ▸ Agents ▸ Command-Line Tool",
    },
    ProtectedSetting {
        key: "agent_skill",
        title: "Agent Skill",
        pane: "Settings ▸ Agents ▸ Agent Skill",
    },
    ProtectedSetting {
        key: "check_for_updates_automatically",
        title: "Check for Updates Automatically",
        pane: "Settings ▸ General",
    },
    ProtectedSetting {
        key: "download_updates_automatically",
        title: "Download and Install Updates Automatically",
        pane: "Settings ▸ General",
    },
    ProtectedSetting {
        key: "stop_simulators_on_quit",
        title: "Shut Down Simulators When Tether Quits",
        pane: "Settings ▸ Simulators",
    },
    ProtectedSetting {
        key: "lookin_tools",
        title: "Let Agents Inspect an App's Views (Lookin)",
        pane: "Settings ▸ Agents",
    },
    // run_goal sends screen text to the agent's vendor through the person's own subscription.
    ProtectedSetting {
        key: "run_goal",
        title: crate::goal::SETTING_TITLE,
        pane: "Settings ▸ Agents",
    },
    ProtectedSetting {
        key: "alert_when_device_needs_me",
        title: "Alert Me When a Device Needs Me",
        pane: "Settings ▸ Agents ▸ Needs You",
    },
    ProtectedSetting {
        key: "screenshot_folder",
        title: "Save Screenshots To",
        pane: "Settings ▸ Capture",
    },
    ProtectedSetting {
        key: "recording_folder",
        title: "Save Recordings To",
        pane: "Settings ▸ Capture",
    },
];

/// What a name from an agent means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingLookup {
    Settable(&'static SettingSpec),
    Protected(&'static ProtectedSetting),
    Unknown,
}

/// `Ask Before Risky Actions`, `ask-before-risky-actions` and `ask_before_risky_actions` all
/// name one setting: case is ignored and spaces and hyphens read as underscores.
pub fn normalize_key(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            ' ' | '-' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// The setting a name stands for: the key, or the title Settings shows.
pub fn lookup(name: &str) -> SettingLookup {
    let key = normalize_key(name);
    if let Some(spec) = SETTABLE
        .iter()
        .find(|s| s.key == key || normalize_key(s.title) == key)
    {
        return SettingLookup::Settable(spec);
    }
    if let Some(setting) = PROTECTED
        .iter()
        .find(|s| s.key == key || normalize_key(s.title) == key)
    {
        return SettingLookup::Protected(setting);
    }
    SettingLookup::Unknown
}

impl SettingSpec {
    /// Reads a value an agent sent. A toggle takes `true`/`false` (also `on`/`off`, `yes`/`no`
    /// and `1`/`0` as text); a choice takes one of its words, ignoring case. Returns the value
    /// as the app takes it: `"true"`, `"false"` or the word.
    pub fn parse_value(&self, value: &Value) -> Result<String, String> {
        match self.kind {
            SettingKind::Toggle => {
                let flag = match value {
                    Value::Bool(flag) => Some(*flag),
                    Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
                        "true" | "on" | "yes" | "1" => Some(true),
                        "false" | "off" | "no" | "0" => Some(false),
                        _ => None,
                    },
                    Value::Number(number) => match number.as_i64() {
                        Some(1) => Some(true),
                        Some(0) => Some(false),
                        _ => None,
                    },
                    _ => None,
                };
                flag.map(|flag| flag.to_string()).ok_or_else(|| {
                    format!(
                        "{} takes true or false; {} is on or off in Settings.",
                        self.key, self.title
                    )
                })
            }
            SettingKind::Choice(words) => {
                let text = match value {
                    Value::String(text) => text.trim().to_ascii_lowercase(),
                    _ => String::new(),
                };
                words
                    .iter()
                    .find(|word| **word == text)
                    .map(|word| (*word).to_owned())
                    .ok_or_else(|| format!("{} takes one of {}.", self.key, words.join(", ")))
            }
        }
    }

    /// The value as JSON: a boolean for a toggle, a string for a choice.
    pub fn json_value(&self, value: &str) -> Value {
        match self.kind {
            SettingKind::Toggle => Value::Bool(value == "true"),
            SettingKind::Choice(_) => Value::String(value.to_owned()),
        }
    }

    /// The value as the person reads it in a question: on, off or the word.
    pub fn display_value(&self, value: &str) -> String {
        match self.kind {
            SettingKind::Toggle => if value == "true" { "on" } else { "off" }.to_owned(),
            SettingKind::Choice(_) => value.to_owned(),
        }
    }

    /// The words a choice accepts; empty for a toggle.
    pub fn choices(&self) -> &'static [&'static str] {
        match self.kind {
            SettingKind::Toggle => &[],
            SettingKind::Choice(words) => words,
        }
    }

    /// The sentence for a setting in [`SETTABLE`] that this host does not offer.
    pub fn not_offered(&self) -> String {
        format!(
            "This Tether does not have the {} setting ({}); get_tether_settings lists the ones it has.",
            self.title, self.key
        )
    }

    /// The accepted values in words, for the schema: `true or false`, `system, light or dark`.
    pub fn accepts(&self) -> String {
        match self.kind {
            SettingKind::Toggle => "true or false".to_owned(),
            SettingKind::Choice(words) => match words.split_last() {
                Some((last, rest)) if !rest.is_empty() => {
                    format!("{} or {last}", rest.join(", "))
                }
                _ => words.join(", "),
            },
        }
    }
}

impl ProtectedSetting {
    /// The one sentence an agent gets when it asks to change this setting.
    pub fn refusal(&self) -> String {
        format!(
            "{} is not a setting an agent may change; the person changes it in {}.",
            self.title, self.pane
        )
    }
}

/// The sentence for a name that is not a setting: the ones an agent can change.
pub fn unknown_refusal(name: &str) -> String {
    let keys: Vec<&str> = SETTABLE.iter().map(|s| s.key).collect();
    format!(
        "Tether has no setting called \"{}\"; the settings an agent can change are {}.",
        name.trim(),
        keys.join(", ")
    )
}

/// One setting's current value, as the app reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingReading {
    pub key: String,
    /// `"true"`, `"false"` or the word, as [`SettingSpec::parse_value`] returns.
    pub value: String,
}

/// One section of an exported diagnostics file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsSection {
    pub title: String,
    /// `collected`, `partly collected`, `failed` or `not collected`.
    pub status: String,
    pub files: u32,
}

/// What `export_diagnostics` wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsExport {
    /// The zip.
    pub path: String,
    pub bytes: u64,
    pub sections: Vec<DiagnosticsSection>,
}

/// The app's settings and diagnostics.
#[async_trait]
pub trait AppHost: Send + Sync {
    /// The current value of every setting in [`SETTABLE`] this host offers. A key it leaves out
    /// is not offered: `get_tether_settings` does not list it and `set_tether_setting` refuses it.
    async fn read_settings(&self) -> Result<Vec<SettingReading>, String>;

    /// Changes one setting this host offers to a value [`SettingSpec::parse_value`] returned, on
    /// the models Settings uses, and answers with a sentence. A refusal is a sentence too.
    async fn change_setting(&self, key: &str, value: &str) -> Result<String, String>;

    /// Whether this host writes a diagnostics zip. When it does not, `export_diagnostics` is not
    /// offered.
    fn exports_diagnostics(&self) -> bool {
        true
    }

    /// Collects the scrubbed diagnostics and writes the zip into `folder`, which exists. Never
    /// opens a window or Finder.
    async fn export_diagnostics(&self, folder: &str) -> Result<DiagnosticsExport, String>;

    /// Whether this host sets up control of a real iPhone or iPad for an agent
    /// (`set_up_device_control` and `remove_device_control`). The app does it from its window
    /// instead; the standalone host does it here.
    fn offers_device_control(&self) -> bool {
        false
    }

    /// Builds and signs the test runner with `team` (`None`: the one used last, else the
    /// environment's) and the bundle identifier prefix, installs it on the device, starts it and
    /// reads the screen once, and remembers the choice. The person has already approved; answers
    /// with a sentence, and a failure says what to do.
    async fn set_up_device_control(
        &self,
        device_id: &str,
        team: Option<&str>,
        bundle_prefix: Option<&str>,
    ) -> Result<String, String> {
        let _ = (device_id, team, bundle_prefix);
        Err("This Tether does not set up control of real devices.".into())
    }

    /// Uninstalls the test runner from the device and forgets the choice.
    async fn remove_device_control(&self, device_id: &str) -> Result<String, String> {
        let _ = device_id;
        Err("This Tether does not set up control of real devices.".into())
    }
}

/// The sections as the tool reports them: `System (collected, 3 files)`.
pub fn describe_sections(sections: &[DiagnosticsSection]) -> Vec<Value> {
    sections
        .iter()
        .map(|s| json!({"section": s.title, "status": s.status, "files": s.files}))
        .collect()
}

#[cfg(any(test, feature = "testing"))]
pub mod fake {
    //! An [`AppHost`] with settings in memory, that records what it was asked.

    use std::sync::Mutex;

    use super::*;

    /// One set-up or removal a fake host was asked for: the device, the team and the bundle
    /// prefix, and whether it was a set-up.
    pub type ControlCall = (String, Option<String>, Option<String>, bool);

    pub struct FakeAppHost {
        values: Mutex<Vec<SettingReading>>,
        changes: Mutex<Vec<(String, String)>>,
        exports: Mutex<Vec<String>>,
        refusal: Mutex<Option<String>>,
        diagnostics: bool,
        /// Whether it sets up control, and the calls it had.
        control: bool,
        control_calls: Mutex<Vec<ControlCall>>,
    }

    impl Default for FakeAppHost {
        fn default() -> Self {
            Self {
                values: Mutex::new(
                    SETTABLE
                        .iter()
                        .map(|s| SettingReading {
                            key: s.key.to_owned(),
                            value: s.default.to_owned(),
                        })
                        .collect(),
                ),
                changes: Mutex::default(),
                exports: Mutex::default(),
                refusal: Mutex::default(),
                diagnostics: true,
                control: false,
                control_calls: Mutex::default(),
            }
        }
    }

    impl FakeAppHost {
        /// A host that offers only `keys`, at their defaults, and writes no diagnostics: what the
        /// standalone host looks like.
        pub fn offering(keys: &[&str]) -> Self {
            let host = Self {
                diagnostics: false,
                ..Self::default()
            };
            host.values
                .lock()
                .unwrap()
                .retain(|r| keys.contains(&r.key.as_str()));
            host
        }

        /// The changes it was asked for, in order: key and value.
        pub fn changes(&self) -> Vec<(String, String)> {
            self.changes.lock().unwrap().clone()
        }

        /// The folders it was asked to export into, in order.
        pub fn exports(&self) -> Vec<String> {
            self.exports.lock().unwrap().clone()
        }

        pub fn value(&self, key: &str) -> Option<String> {
            self.values
                .lock()
                .unwrap()
                .iter()
                .find(|r| r.key == key)
                .map(|r| r.value.clone())
        }

        /// A host that also sets up control of real devices, as the standalone host does.
        pub fn controlling(self) -> Self {
            Self {
                control: true,
                ..self
            }
        }

        /// The set-ups and removals it was asked for, in order.
        pub fn control_calls(&self) -> Vec<ControlCall> {
            self.control_calls.lock().unwrap().clone()
        }

        /// Every later change and export fails with `message`.
        pub fn refuse(&self, message: &str) {
            *self.refusal.lock().unwrap() = Some(message.to_owned());
        }
    }

    #[async_trait]
    impl AppHost for FakeAppHost {
        async fn read_settings(&self) -> Result<Vec<SettingReading>, String> {
            Ok(self.values.lock().unwrap().clone())
        }

        async fn change_setting(&self, key: &str, value: &str) -> Result<String, String> {
            if let Some(message) = self.refusal.lock().unwrap().clone() {
                return Err(message);
            }
            self.changes
                .lock()
                .unwrap()
                .push((key.to_owned(), value.to_owned()));
            if let Some(reading) = self
                .values
                .lock()
                .unwrap()
                .iter_mut()
                .find(|r| r.key == key)
            {
                reading.value = value.to_owned();
            }
            Ok(format!("Set {key} to {value}."))
        }

        fn exports_diagnostics(&self) -> bool {
            self.diagnostics
        }

        async fn export_diagnostics(&self, folder: &str) -> Result<DiagnosticsExport, String> {
            if let Some(message) = self.refusal.lock().unwrap().clone() {
                return Err(message);
            }
            self.exports.lock().unwrap().push(folder.to_owned());
            Ok(DiagnosticsExport {
                path: format!("{folder}/Tether Diagnostics 2026-12-04.zip"),
                bytes: 2048,
                sections: vec![
                    DiagnosticsSection {
                        title: "System".into(),
                        status: "collected".into(),
                        files: 2,
                    },
                    DiagnosticsSection {
                        title: "Logs".into(),
                        status: "partly collected".into(),
                        files: 1,
                    },
                ],
            })
        }

        fn offers_device_control(&self) -> bool {
            self.control
        }

        async fn set_up_device_control(
            &self,
            device_id: &str,
            team: Option<&str>,
            bundle_prefix: Option<&str>,
        ) -> Result<String, String> {
            if let Some(message) = self.refusal.lock().unwrap().clone() {
                return Err(message);
            }
            self.control_calls.lock().unwrap().push((
                device_id.to_owned(),
                team.map(str::to_owned),
                bundle_prefix.map(str::to_owned),
                true,
            ));
            Ok("Tether can now control the device.".into())
        }

        async fn remove_device_control(&self, device_id: &str) -> Result<String, String> {
            if let Some(message) = self.refusal.lock().unwrap().clone() {
                return Err(message);
            }
            self.control_calls
                .lock()
                .unwrap()
                .push((device_id.to_owned(), None, None, false));
            Ok("Removed Tether's test runner from the device.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique_and_never_both_settable_and_protected() {
        let mut keys: Vec<&str> = SETTABLE
            .iter()
            .map(|s| s.key)
            .chain(PROTECTED.iter().map(|p| p.key))
            .collect();
        let count = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), count);
        for spec in SETTABLE {
            assert_eq!(spec.key, normalize_key(spec.key), "{}", spec.key);
            assert!(spec.parse_value(&spec.json_value(spec.default)).is_ok());
        }
    }

    #[test]
    fn each_setting_names_a_pane_of_the_macs_settings() {
        for spec in SETTABLE {
            assert!(
                ["General", "Appearance", "Simulators", "Capture", "Agents"].contains(&spec.pane),
                "{}: {}",
                spec.key,
                spec.pane
            );
        }
        let format = SETTABLE
            .iter()
            .find(|s| s.key == "recording_format")
            .unwrap();
        assert_eq!(format.choices(), ["mp4", "mov"]);
        assert_eq!(SETTABLE[2].choices(), [] as [&str; 0]);
        assert_eq!(
            format.not_offered(),
            "This Tether does not have the Recording Format setting (recording_format); get_tether_settings lists the ones it has."
        );
    }

    #[test]
    fn the_settings_that_guard_the_person_are_never_settable() {
        for key in [
            "mcp_server",
            "ask_before_risky_actions",
            "always_allowed_actions",
            "automation_mode",
            "saved_passcodes",
            "remote_control",
            "open_at_login",
            "command_line_tool",
            "check_for_updates_automatically",
            "download_updates_automatically",
        ] {
            assert!(
                matches!(lookup(key), SettingLookup::Protected(_)),
                "{key} must be refused"
            );
        }
    }

    #[test]
    fn a_name_matches_by_key_or_title_ignoring_case() {
        for name in ["slim_simulators", "Slim Simulators", " slim-simulators "] {
            assert!(
                matches!(lookup(name), SettingLookup::Settable(s) if s.key == "slim_simulators"),
                "{name}"
            );
        }
        assert!(matches!(
            lookup("Ask Before Risky Actions"),
            SettingLookup::Protected(p) if p.key == "ask_before_risky_actions"
        ));
        assert_eq!(lookup("volume"), SettingLookup::Unknown);
    }

    #[test]
    fn toggles_and_choices_read_what_agents_send() {
        let touches = SETTABLE.iter().find(|s| s.key == "show_touches").unwrap();
        assert_eq!(touches.parse_value(&json!(true)).unwrap(), "true");
        assert_eq!(touches.parse_value(&json!("Off")).unwrap(), "false");
        assert_eq!(touches.parse_value(&json!(1)).unwrap(), "true");
        assert!(touches.parse_value(&json!("maybe")).is_err());
        assert!(touches.parse_value(&json!(2)).is_err());
        assert!(touches.parse_value(&json!(null)).is_err());
        let appearance = SETTABLE.iter().find(|s| s.key == "appearance").unwrap();
        assert_eq!(appearance.parse_value(&json!(" Dark ")).unwrap(), "dark");
        let error = appearance.parse_value(&json!("sepia")).unwrap_err();
        assert_eq!(error, "appearance takes one of system, light, dark.");
        assert!(appearance.parse_value(&json!(true)).is_err());
        assert_eq!(appearance.accepts(), "system, light or dark");
        assert_eq!(touches.accepts(), "true or false");
        assert_eq!(touches.display_value("true"), "on");
        assert_eq!(touches.json_value("false"), json!(false));
        assert_eq!(appearance.json_value("dark"), json!("dark"));
    }

    #[test]
    fn a_refusal_is_one_sentence_naming_the_pane() {
        let SettingLookup::Protected(setting) = lookup("automation_mode") else {
            panic!("protected");
        };
        assert_eq!(
            setting.refusal(),
            "When a Device Is Locked is not a setting an agent may change; the person changes it in Settings ▸ Automation."
        );
        let unknown = unknown_refusal(" volume ");
        assert!(unknown.starts_with("Tether has no setting called \"volume\""));
        assert!(unknown.contains("appearance, play_sound_for_requests"));
        assert!(!unknown.contains("mcp_server"));
    }
}
