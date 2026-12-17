//! The tools about Tether itself: `get_tether_settings`, `set_tether_setting` and
//! `export_diagnostics`.
//!
//! None of them takes a device. Reading the settings and exporting diagnostics ask no one: the
//! first changes nothing, and the second only writes a scrubbed file on this Mac. Changing a
//! setting asks the person first, with the setting, its old value and the new one, because it
//! changes their app. What can be changed is one table ([`crate::app_host::SETTABLE`]); a name
//! outside it is refused here, before anyone is asked, with the pane where the person changes it.
//! A host offers the part of that table it has (the keys its `read_settings` returns): the
//! settings are listed and changed only there, and a key it does not offer is refused before
//! anyone is asked. A paired browser reads and changes the same settings without being asked
//! (pairing is its consent, see `remote.rs`).

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use super::args::{Args, expand_tilde};
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::app_host::{
    AppHost, DiagnosticsExport, PROTECTED, SETTABLE, SettingLookup, SettingSpec, lookup,
    unknown_refusal,
};

#[derive(Debug, Clone, PartialEq)]
pub enum TetherCall {
    GetSettings,
    SetSetting {
        spec: &'static SettingSpec,
        /// As [`SettingSpec::parse_value`] returns it.
        value: String,
    },
    ExportDiagnostics {
        /// `None`: the downloads folder.
        folder: Option<PathBuf>,
    },
}

// MARK: Catalog entries

impl Tool {
    /// The tools an app host serves.
    pub fn is_tether_app(self) -> bool {
        matches!(
            self,
            Self::GetTetherSettings | Self::SetTetherSetting | Self::ExportDiagnostics
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::GetTetherSettings => "get_tether_settings",
        Tool::SetTetherSetting => "set_tether_setting",
        Tool::ExportDiagnostics => "export_diagnostics",
        other => unreachable!("{other:?} is not a Tether app tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::GetTetherSettings => "Read Tether's settings",
        Tool::SetTetherSetting => "Change a Tether setting",
        Tool::ExportDiagnostics => "Export diagnostics",
        other => unreachable!("{other:?} is not a Tether app tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::GetTetherSettings => {
            "Read the settings of Tether itself that an agent may change (in the app: appearance, the sound for requests, slim simulators, the menu bar item, the mirror's device frame and touches, and screenshot and recording options; the standalone host has only the ones that change what it does itself) as JSON: each with its key, title, the Settings pane it is in, current value, accepted values (and for a choice, choices) and one short line on what it does. Not device settings (get_device_settings). Safety, automation, remote access, the login item, the command-line tool and updates are the person's alone; set_tether_setting refuses them."
        }
        Tool::SetTetherSetting => {
            "Change one of Tether's own settings that get_tether_settings lists (a setting it does not list is refused), after the user approves; the question names the setting, its old value and the new one. The change reaches the running app at once, as if made in Settings, and lasts until changed back. Use it only when the user asks. Anything else is refused without asking, with where the person changes it: the MCP server, Safety, Automation, remote access, the login item, the command-line tool and updates are never an agent's to change."
        }
        Tool::ExportDiagnostics => {
            "Write Tether's diagnostics to a zip on this Mac and return its path and the sections it holds: the same file as Help ▸ Export Diagnostics…, with names, the user name, the home folder, serial numbers and device identifiers removed. It goes to ~/Downloads unless folder says otherwise. Nothing is sent anywhere and no window opens. Use it when the user wants to attach diagnostics to a bug report, or to look into why Tether misbehaves."
        }
        other => unreachable!("{other:?} is not a Tether app tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::GetTetherSettings => {}
        Tool::SetTetherSetting => {
            required.extend(["key", "value"]);
            let keys: Vec<&str> = SETTABLE.iter().map(|s| s.key).collect();
            properties.insert(
                "key".into(),
                json!({"type": "string", "description": "The setting to change; get_tether_settings lists them and says what each takes.", "enum": keys}),
            );
            let accepted: Vec<String> = SETTABLE
                .iter()
                .map(|s| format!("{}: {}", s.key, s.accepts()))
                .collect();
            properties.insert(
                "value".into(),
                json!({"anyOf": [{"type": "string"}, {"type": "number"}, {"type": "boolean"}], "description": format!("The new value. {}.", accepted.join("; "))}),
            );
        }
        Tool::ExportDiagnostics => {
            properties.insert(
                "folder".into(),
                json!({"type": "string", "description": "Absolute path of the folder to write the zip into; it is created when missing. Default ~/Downloads."}),
            );
        }
        other => unreachable!("{other:?} is not a Tether app tool"),
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Parsing

impl TetherCall {
    pub fn parse(tool: Tool, args: &Args, home: &std::path::Path) -> Result<Self, ToolFailure> {
        match tool {
            Tool::GetTetherSettings => Ok(Self::GetSettings),
            Tool::SetTetherSetting => {
                let key = args.required_string("key")?;
                let Some(value) = args.value("value") else {
                    return Err(args.required_error("value"));
                };
                match lookup(&key) {
                    SettingLookup::Protected(setting) => {
                        Err(ToolFailure::Failed(setting.refusal()))
                    }
                    SettingLookup::Unknown => Err(ToolFailure::Failed(unknown_refusal(&key))),
                    SettingLookup::Settable(spec) => {
                        let value = spec.parse_value(value).map_err(ToolFailure::Invalid)?;
                        Ok(Self::SetSetting { spec, value })
                    }
                }
            }
            Tool::ExportDiagnostics => {
                let folder = match args.non_empty("folder")? {
                    None => None,
                    Some(text) => {
                        let expanded = expand_tilde(&text, home);
                        if !expanded.starts_with('/') {
                            return Err(ToolFailure::Invalid(
                                "export_diagnostics: \"folder\" must be an absolute path on this Mac."
                                    .into(),
                            ));
                        }
                        Some(PathBuf::from(expanded))
                    }
                };
                Ok(Self::ExportDiagnostics { folder })
            }
            other => unreachable!("{other:?} is not a Tether app tool"),
        }
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::GetSettings => "Read Tether's settings".into(),
            Self::SetSetting { spec, value } => {
                format!("Set {} to {}", spec.title, spec.display_value(value))
            }
            Self::ExportDiagnostics { .. } => "Export diagnostics".into(),
        }
    }

    /// The question before a change: title, detail and what completes "The user declined to …".
    /// `None` when there is nothing to ask: another call, or a value the setting already has.
    pub fn approval(&self, client: &str, current: &str) -> Option<(String, String, String)> {
        let Self::SetSetting { spec, value } = self else {
            return None;
        };
        if current == value {
            return None;
        }
        let old = spec.display_value(current);
        let new = spec.display_value(value);
        Some((
            format!("Change Tether's {} setting?", spec.title),
            format!(
                "{client} wants to change {} (settings key {}) from {old} to {new}.",
                spec.title, spec.key
            ),
            format!("change {} to {new}", spec.title),
        ))
    }
}

// MARK: Running

fn app_host(host: &ToolHost) -> Result<&std::sync::Arc<dyn AppHost>, ToolFailure> {
    host.app
        .as_ref()
        .ok_or_else(|| ToolFailure::Failed("This Tether has no settings to read or change.".into()))
}

/// The current value of `spec`, from the host's readings. A setting the host did not report is
/// one it does not offer, and is refused.
pub async fn current_value(host: &ToolHost, spec: &SettingSpec) -> Result<String, ToolFailure> {
    let readings = app_host(host)?
        .read_settings()
        .await
        .map_err(ToolFailure::Failed)?;
    readings
        .into_iter()
        .find(|r| r.key == spec.key)
        .map(|r| r.value)
        .ok_or_else(|| ToolFailure::Failed(spec.not_offered()))
}

pub async fn run(host: &ToolHost, call: &TetherCall) -> Result<ToolOutput, ToolFailure> {
    match call {
        TetherCall::GetSettings => get(host).await,
        TetherCall::SetSetting { spec, value } => set(host, spec, value).await,
        TetherCall::ExportDiagnostics { folder } => export(host, folder.as_deref()).await,
    }
}

async fn get(host: &ToolHost) -> Result<ToolOutput, ToolFailure> {
    let readings = app_host(host)?
        .read_settings()
        .await
        .map_err(ToolFailure::Failed)?;
    // Only the settings this host offers, in the table's order.
    let entries: Vec<String> = SETTABLE
        .iter()
        .filter_map(|spec| {
            let value = readings.iter().find(|r| r.key == spec.key)?;
            let mut entry = Map::new();
            entry.insert("key".into(), json!(spec.key));
            entry.insert("title".into(), json!(spec.title));
            entry.insert("pane".into(), json!(spec.pane));
            entry.insert("value".into(), spec.json_value(&value.value));
            if !spec.choices().is_empty() {
                entry.insert("choices".into(), json!(spec.choices()));
            }
            entry.insert("accepts".into(), json!(spec.accepts()));
            entry.insert("line".into(), json!(spec.line));
            Some(format!("    {}", Value::Object(entry)))
        })
        .collect();
    let person_only: Vec<&str> = PROTECTED.iter().map(|p| p.key).collect();
    let settings = if entries.is_empty() {
        "[]".to_owned()
    } else {
        format!("[\n{}\n  ]", entries.join(",\n"))
    };
    let text = format!(
        "{{\n  \"settings\": {settings},\n  \"only_the_person_changes\": {}\n}}",
        json!(person_only)
    );
    Ok(ToolOutput::text(text).with_summary("Read Tether's settings"))
}

async fn set(
    host: &ToolHost,
    spec: &'static SettingSpec,
    value: &str,
) -> Result<ToolOutput, ToolFailure> {
    let old = current_value(host, spec).await?;
    let new = spec.display_value(value);
    if old == value {
        return Ok(
            ToolOutput::text(format!("{} is already {new}; nothing changed.", spec.title))
                .with_summary(format!("{} was already {new}", spec.title)),
        );
    }
    let message = app_host(host)?
        .change_setting(spec.key, value)
        .await
        .map_err(ToolFailure::Failed)?;
    Ok(ToolOutput::text(format!(
        "Changed {} from {} to {new}. {message}",
        spec.title,
        spec.display_value(&old)
    ))
    .with_summary(format!("Set {} to {new}", spec.title)))
}

async fn export(
    host: &ToolHost,
    folder: Option<&std::path::Path>,
) -> Result<ToolOutput, ToolFailure> {
    let app = app_host(host)?;
    let folder = folder.unwrap_or(&host.paths.downloads);
    tokio::fs::create_dir_all(folder).await.map_err(|error| {
        ToolFailure::Failed(format!(
            "Could not make the folder {}: {error}.",
            folder.display()
        ))
    })?;
    let export = app
        .export_diagnostics(&folder.to_string_lossy())
        .await
        .map_err(ToolFailure::Failed)?;
    Ok(ToolOutput::text(describe(&export)).with_summary("Exported diagnostics"))
}

fn describe(export: &DiagnosticsExport) -> String {
    let size = if export.bytes >= 1024 * 1024 {
        format!("{:.1} MB", export.bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", export.bytes.div_ceil(1024))
    };
    let mut lines = vec![format!(
        "Wrote Tether's diagnostics to {} ({size}). Names, the user name, the home folder, serial numbers and device identifiers were removed; nothing was sent anywhere.",
        export.path
    )];
    lines.push("Sections:".into());
    for section in &export.sections {
        let files = if section.files == 1 { "file" } else { "files" };
        lines.push(format!(
            "- {} ({}, {} {files})",
            section.title, section.status, section.files
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(tool: Tool, args: Value) -> Result<TetherCall, ToolFailure> {
        let map = args.as_object().unwrap();
        TetherCall::parse(
            tool,
            &Args::new(tool.name(), map),
            std::path::Path::new("/Users/test"),
        )
    }

    #[test]
    fn names_titles_and_schemas() {
        for tool in [
            Tool::GetTetherSettings,
            Tool::SetTetherSetting,
            Tool::ExportDiagnostics,
        ] {
            assert!(tool.is_tether_app());
            assert!(!tool.title().is_empty());
        }
        let schema = input_schema(Tool::SetTetherSetting);
        assert_eq!(schema["required"], json!(["key", "value"]));
        let keys = schema["properties"]["key"]["enum"].as_array().unwrap();
        assert_eq!(keys.len(), SETTABLE.len());
        assert!(!keys.contains(&json!("ask_before_risky_actions")));
        let value = schema["properties"]["value"]["description"]
            .as_str()
            .unwrap();
        assert!(
            value.contains("appearance: system, light or dark"),
            "{value}"
        );
        assert!(value.contains("show_touches: true or false"), "{value}");
        assert!(
            input_schema(Tool::GetTetherSettings)["properties"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            input_schema(Tool::ExportDiagnostics)["properties"]["folder"]["type"],
            "string"
        );
    }

    #[test]
    fn set_parses_a_known_key_and_its_value() {
        let call = parse(
            Tool::SetTetherSetting,
            json!({"key": "Slim Simulators", "value": "off"}),
        )
        .unwrap();
        let TetherCall::SetSetting { spec, value } = call else {
            panic!("set");
        };
        assert_eq!(spec.key, "slim_simulators");
        assert_eq!(value, "false");
    }

    #[test]
    fn set_refuses_protected_and_unknown_keys_before_looking_at_the_value() {
        let refused = parse(
            Tool::SetTetherSetting,
            json!({"key": "ask_before_risky_actions", "value": "garbage"}),
        )
        .unwrap_err();
        assert_eq!(
            refused,
            ToolFailure::Failed(
                "Ask Before Risky Actions is not a setting an agent may change; the person changes it in Settings ▸ Agents ▸ Safety.".into()
            )
        );
        let unknown = parse(Tool::SetTetherSetting, json!({"key": "volume", "value": 1}))
            .unwrap_err()
            .to_string();
        assert!(
            unknown.contains("no setting called \"volume\""),
            "{unknown}"
        );
        assert!(unknown.contains("slim_simulators"), "{unknown}");
    }

    #[test]
    fn set_needs_both_arguments_and_a_value_the_setting_takes() {
        assert!(matches!(
            parse(Tool::SetTetherSetting, json!({"value": true})),
            Err(ToolFailure::Invalid(_))
        ));
        assert!(matches!(
            parse(Tool::SetTetherSetting, json!({"key": "show_touches"})),
            Err(ToolFailure::Invalid(_))
        ));
        let bad = parse(
            Tool::SetTetherSetting,
            json!({"key": "appearance", "value": "sepia"}),
        )
        .unwrap_err();
        assert_eq!(
            bad,
            ToolFailure::Invalid("appearance takes one of system, light, dark.".into())
        );
    }

    #[test]
    fn the_question_names_the_setting_and_both_values() {
        let call = parse(
            Tool::SetTetherSetting,
            json!({"key": "appearance", "value": "dark"}),
        )
        .unwrap();
        let (title, detail, what) = call.approval("Claude Code", "system").unwrap();
        assert_eq!(title, "Change Tether's Appearance setting?");
        assert_eq!(
            detail,
            "Claude Code wants to change Appearance (settings key appearance) from system to dark."
        );
        assert_eq!(what, "change Appearance to dark");
        // Nothing to ask when the value would not change.
        assert_eq!(call.approval("Claude Code", "dark"), None);
        let toggle = parse(
            Tool::SetTetherSetting,
            json!({"key": "show_touches", "value": false}),
        )
        .unwrap();
        let (_, detail, _) = toggle.approval("Codex", "true").unwrap();
        assert!(detail.ends_with("from on to off."), "{detail}");
        assert_eq!(TetherCall::GetSettings.approval("x", "y"), None);
    }

    #[test]
    fn export_reads_an_absolute_or_home_folder() {
        assert_eq!(
            parse(Tool::ExportDiagnostics, json!({})).unwrap(),
            TetherCall::ExportDiagnostics { folder: None }
        );
        assert_eq!(
            parse(Tool::ExportDiagnostics, json!({"folder": "~/Desktop/Bug"})).unwrap(),
            TetherCall::ExportDiagnostics {
                folder: Some(PathBuf::from("/Users/test/Desktop/Bug"))
            }
        );
        assert!(matches!(
            parse(Tool::ExportDiagnostics, json!({"folder": "reports"})),
            Err(ToolFailure::Invalid(_))
        ));
    }

    #[test]
    fn summaries_say_what_changed() {
        assert_eq!(TetherCall::GetSettings.summary(), "Read Tether's settings");
        let call = parse(
            Tool::SetTetherSetting,
            json!({"key": "show_in_menu_bar", "value": true}),
        )
        .unwrap();
        assert_eq!(call.summary(), "Set Show Tether in the Menu Bar to on");
    }
}
