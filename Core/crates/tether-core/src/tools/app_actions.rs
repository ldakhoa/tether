//! The app-action tools: `send_push_notification`, `set_app_permission`, `set_status_bar`,
//! `clear_status_bar` and `reset_keychain`, and the language, region and time zone a launch can
//! carry (`launch_app`'s `language`, `locale` and `time_zone`).
//!
//! They put the app under test into a state: a notification arrives, a permission is granted or
//! refused, the status bar is tidy, the keychain is empty. Only `reset_keychain` asks the user
//! first, because it deletes what every app on the device saved. The rest are undone by the next
//! call, like `launch_app` and `set_location`, and take the device's turn.
//!
//! A device that cannot do one of them fails with a sentence saying so, not a generic error.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::app_actions::*;
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DeviceError};

#[derive(Debug, Clone, PartialEq)]
pub enum AppActionsCall {
    SendPush {
        /// The payload as it is sent to the device: compact JSON.
        payload: Vec<u8>,
        bundle_id: String,
    },
    SetPermission {
        change: PermissionChange,
        service: PrivacyService,
        /// `None` is every app, and only with a reset.
        bundle_id: Option<String>,
    },
    SetStatusBar(StatusBarOverride),
    ClearStatusBar,
    ResetKeychain,
}

// MARK: Catalog entries

impl Tool {
    pub fn is_app_actions(self) -> bool {
        matches!(
            self,
            Self::SendPushNotification
                | Self::SetAppPermission
                | Self::SetStatusBar
                | Self::ClearStatusBar
                | Self::ResetKeychain
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::SendPushNotification => "send_push_notification",
        Tool::SetAppPermission => "set_app_permission",
        Tool::SetStatusBar => "set_status_bar",
        Tool::ClearStatusBar => "clear_status_bar",
        Tool::ResetKeychain => "reset_keychain",
        other => unreachable!("{other:?} is not an app-action tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::SendPushNotification => "Send push notification",
        Tool::SetAppPermission => "Set app permission",
        Tool::SetStatusBar => "Set status bar",
        Tool::ClearStatusBar => "Clear status bar",
        Tool::ResetKeychain => "Reset keychain",
        other => unreachable!("{other:?} is not an app-action tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::SendPushNotification => {
            "Deliver a push notification to an app on a simulator, as if a push server had sent it, to test how the app handles it: a banner, a badge, a silent update, a deep link in the payload. Give the payload as a JSON object with an \"aps\" object (at most 4096 bytes) and the app's bundle_id, or name the app in the payload under \"Simulator Target Bundle\". The app must be installed, and a banner shows only when the app has permission to notify. On a simulator, set_app_permission can grant notification permission."
        }
        Tool::SetAppPermission => {
            "Grant, revoke or reset one permission of an app on a simulator or Android device (calendar, contacts, location, photos, microphone, motion, reminders, Siri, or all of them), to test the app when it is allowed, refused or about to ask. reset forgets the answer so the app asks again, for one app or, without bundle_id, for every app. The device may quit the app when it is running, so launch it again afterwards. Simulators also support camera, notifications, critical alerts, limited photos, speech, Face ID, tracking and HomeKit."
        }
        Tool::SetStatusBar => {
            "Override what the status bar shows on a simulator or Android device (time, data network, Wi-Fi and cellular signal, carrier name, battery), for screenshots and recordings. It sets exactly the fields given, and fields left out show the real value; clean: true starts from the preset (9:41, full signal, full battery), and any field given as well replaces the preset's. The override stays until clear_status_bar."
        }
        Tool::ClearStatusBar => {
            "Remove every status bar override, so the status bar shows the real time, signal and battery again."
        }
        Tool::ResetKeychain => {
            "Empty the keychain of a simulator, after the user approves: every app on the device loses the passwords and tokens it saved, and a certificate the keychain was told to trust may need trusting again. Use it to test a first launch or a signed-out app."
        }
        other => unreachable!("{other:?} is not an app-action tool"),
    }
}

fn device_property() -> Value {
    json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."})
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert("device".into(), device_property());
    let mut required: Vec<&str> = Vec::new();
    match tool {
        Tool::SendPushNotification => {
            required.push("payload");
            properties.insert(
                "payload".into(),
                json!({
                    "type": "object",
                    "description": format!("The notification as a push server would send it: a JSON object with an \"aps\" object, at most {PUSH_MAXIMUM_SIZE} bytes, e.g. {{\"aps\": {{\"alert\": {{\"title\": \"Hello\", \"body\": \"World\"}}, \"badge\": 1, \"sound\": \"default\"}}}}."),
                }),
            );
            properties.insert(
                "bundle_id".into(),
                json!({"type": "string", "description": format!("Bundle identifier of the app to notify. Optional when the payload names it under \"{PUSH_TARGET_BUNDLE_KEY}\".")}),
            );
        }
        Tool::SetAppPermission => {
            required.extend(["action", "service"]);
            properties.insert(
                "action".into(),
                json!({"type": "string", "description": "\"grant\" allows without the app asking, \"revoke\" refuses without it asking, \"reset\" forgets the answer so the app asks again.", "enum": PermissionChange::names()}),
            );
            properties.insert(
                "service".into(),
                json!({"type": "string", "description": "What the app asks for. \"location\" is while in use, \"location-always\" at all times; \"contacts-limited\" is chosen contacts only; \"photos-add\" is adding to the library without reading it; \"all\" is every service.", "enum": PrivacyService::names()}),
            );
            properties.insert(
                "bundle_id".into(),
                json!({"type": "string", "description": "Bundle identifier of the app. Required to grant or revoke; reset without it applies to every app."}),
            );
        }
        Tool::SetStatusBar => {
            properties.insert(
                "time".into(),
                json!({"type": "string", "description": "The clock text, e.g. \"9:41\"."}),
            );
            properties.insert(
                "data_network".into(),
                json!({"type": "string", "description": "The data network indicator; \"hide\" shows none.", "enum": DataNetwork::names()}),
            );
            properties.insert(
                "wifi_mode".into(),
                json!({"type": "string", "enum": WifiMode::names()}),
            );
            properties.insert(
                "wifi_bars".into(),
                json!({"type": "integer", "description": "Wi-Fi signal bars, 0 to 3.", "minimum": 0, "maximum": StatusBarOverride::WIFI_BARS_MAX}),
            );
            properties.insert(
                "cellular_mode".into(),
                json!({"type": "string", "enum": CellularMode::names()}),
            );
            properties.insert(
                "cellular_bars".into(),
                json!({"type": "integer", "description": "Cellular signal bars, 0 to 4.", "minimum": 0, "maximum": StatusBarOverride::CELLULAR_BARS_MAX}),
            );
            properties.insert(
                "operator_name".into(),
                json!({"type": "string", "description": "The carrier's name; an empty string shows none."}),
            );
            properties.insert(
                "battery_state".into(),
                json!({"type": "string", "enum": BatteryState::names()}),
            );
            properties.insert(
                "battery_level".into(),
                json!({"type": "integer", "description": "Battery level in percent, 0 to 100.", "minimum": 0, "maximum": StatusBarOverride::BATTERY_LEVEL_MAX}),
            );
            properties.insert(
                "clean".into(),
                json!({"type": "boolean", "description": "Start from the preset in Apple's screenshots: 9:41, full Wi-Fi and cellular signal, no carrier name, a full battery. Fields given as well replace the preset's."}),
            );
        }
        _ => {}
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Launch overrides

/// The properties `launch_app` gains: the language, region and time zone of one launch.
pub fn launch_input_properties() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "language".into(),
        json!({"type": "string", "description": "Start the app in this language for this launch only, as a language tag such as \"fr\" or \"zh-Hans\". The device and every other app keep their language; to change the whole device, use set_device_language. Apps show the language only when they are localised for it."}),
    );
    properties.insert(
        "locale".into(),
        json!({"type": "string", "description": "Start the app with this region for this launch only, as a locale identifier such as \"fr_FR\"; dates, numbers and currency follow it. To change the region of the whole device, use set_device_language."}),
    );
    // TIME ZONE
    properties.insert("time_zone".into(), time_zone_property());
    properties
}

/// TIME ZONE: the schema entry of `time_zone`.
fn time_zone_property() -> Value {
    json!({"type": "string", "description": "Start the app in this time zone for this launch only, as an identifier such as \"Europe/Paris\"."})
}

/// Letters, digits and the punctuation language tags and locale identifiers use.
fn is_locale_text(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '@' | '=' | '.'))
}

/// `launch_app`'s `language`, `locale` and `time_zone`. Surrounding white space is dropped and a
/// blank value counts as not given.
pub fn parse_launch_overrides(args: &Args) -> Result<LaunchOverrides, ToolFailure> {
    let text = |key: &str| -> Result<Option<String>, ToolFailure> {
        Ok(args
            .string(key)?
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()))
    };
    let language = text("language")?;
    if let Some(language) = &language
        && !is_locale_text(language)
    {
        return Err(args.invalid("language", "a language tag such as \"fr\" or \"zh-Hans\""));
    }
    let locale = text("locale")?;
    if let Some(locale) = &locale
        && !is_locale_text(locale)
    {
        return Err(args.invalid("locale", "a locale identifier such as \"fr_FR\""));
    }
    // TIME ZONE
    let time_zone = text("time_zone")?;
    if let Some(time_zone) = &time_zone
        && !is_time_zone(time_zone)
    {
        return Err(args.invalid(
            "time_zone",
            "a time zone identifier such as \"Europe/Paris\"",
        ));
    }
    Ok(LaunchOverrides {
        language,
        locale,
        time_zone,
    })
}

// MARK: Parsing

impl AppActionsCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        Ok(match tool {
            Tool::SendPushNotification => parse_push(args)?,
            Tool::SetAppPermission => parse_permission(args)?,
            Tool::SetStatusBar => Self::SetStatusBar(parse_status_bar(args)?),
            Tool::ClearStatusBar => Self::ClearStatusBar,
            Tool::ResetKeychain => Self::ResetKeychain,
            other => unreachable!("{other:?} is not an app-action tool"),
        })
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        match self {
            Self::SendPush { bundle_id, .. } => format!("Send a push notification to {bundle_id}"),
            Self::SetPermission {
                change,
                service,
                bundle_id,
            } => {
                let app = bundle_id.as_deref().unwrap_or("every app");
                format!(
                    "{} {} for {app}",
                    capitalised(change.as_str()),
                    service.as_str()
                )
            }
            Self::SetStatusBar(_) => "Override the status bar".into(),
            Self::ClearStatusBar => "Clear the status bar override".into(),
            Self::ResetKeychain => "Reset the keychain".into(),
        }
    }

    /// For the calls that ask first: the question (title, detail) and what is being allowed.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Self::ResetKeychain = self else {
            return None;
        };
        Some((
            format!("Reset the keychain of {device}?"),
            format!(
                "{client} wants to empty the keychain, so every app on {device} loses the passwords and tokens it saved."
            ),
            "reset the keychain".into(),
        ))
    }
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn trimmed(args: &Args, key: &str) -> Result<Option<String>, ToolFailure> {
    Ok(args
        .string(key)?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty()))
}

fn parse_push(args: &Args) -> Result<AppActionsCall, ToolFailure> {
    let payload = match args.value("payload") {
        None => return Err(args.required_error("payload")),
        Some(object @ Value::Object(_)) => object.clone(),
        // Models sometimes send the object as text.
        Some(Value::String(text)) => serde_json::from_str::<Value>(text).map_err(|_| {
            args.invalid(
                "payload",
                "a JSON object, starting with { and ending with }",
            )
        })?,
        Some(other) => other.clone(),
    };
    let bytes = push_payload_bytes(&payload).map_err(|problem| {
        ToolFailure::Invalid(format!(
            "{}: \"payload\" {}.",
            args.tool,
            problem.describe()
        ))
    })?;
    let bundle_id = trimmed(args, "bundle_id")?
        .or_else(|| push_target_bundle_id(&payload))
        .ok_or_else(|| {
            ToolFailure::Invalid(format!(
                "{}: name the app: give \"bundle_id\", or put its bundle id in the payload under \"{PUSH_TARGET_BUNDLE_KEY}\".",
                args.tool
            ))
        })?;
    Ok(AppActionsCall::SendPush {
        payload: bytes,
        bundle_id,
    })
}

fn parse_permission(args: &Args) -> Result<AppActionsCall, ToolFailure> {
    let names = PermissionChange::names();
    let change = args
        .choice("action", &names)?
        .and_then(PermissionChange::from_name)
        .ok_or_else(|| args.required_error("action"))?;
    let names = PrivacyService::names();
    let service = args
        .choice("service", &names)?
        .and_then(PrivacyService::from_name)
        .ok_or_else(|| args.required_error("service"))?;
    let bundle_id = trimmed(args, "bundle_id")?;
    if bundle_id.is_none() && change != PermissionChange::Reset {
        return Err(ToolFailure::Invalid(format!(
            "{}: \"bundle_id\" is required to {}; only reset may leave it out, to reset every app.",
            args.tool,
            change.as_str()
        )));
    }
    Ok(AppActionsCall::SetPermission {
        change,
        service,
        bundle_id,
    })
}

fn parse_status_bar(args: &Args) -> Result<StatusBarOverride, ToolFailure> {
    fn named<T: Copy>(
        args: &Args,
        key: &str,
        names: Vec<&'static str>,
        from_name: fn(&str) -> Option<T>,
    ) -> Result<Option<T>, ToolFailure> {
        Ok(args.choice(key, &names)?.and_then(from_name))
    }
    let clean = args.bool("clean")?.unwrap_or(false);
    let time = match args.string("time")? {
        None => None,
        Some(text) if text.trim().is_empty() => {
            return Err(args.invalid("time", "a time such as \"9:41\""));
        }
        Some(text) => Some(text.trim().to_owned()),
    };
    let given = StatusBarOverride {
        time,
        data_network: named(
            args,
            "data_network",
            DataNetwork::names(),
            DataNetwork::from_name,
        )?,
        wifi_mode: named(args, "wifi_mode", WifiMode::names(), WifiMode::from_name)?,
        wifi_bars: args
            .int("wifi_bars", 0, StatusBarOverride::WIFI_BARS_MAX)?
            .map(|bars| bars as u8),
        cellular_mode: named(
            args,
            "cellular_mode",
            CellularMode::names(),
            CellularMode::from_name,
        )?,
        cellular_bars: args
            .int("cellular_bars", 0, StatusBarOverride::CELLULAR_BARS_MAX)?
            .map(|bars| bars as u8),
        operator_name: args
            .string("operator_name")?
            .map(|name| name.trim().to_owned()),
        battery_state: named(
            args,
            "battery_state",
            BatteryState::names(),
            BatteryState::from_name,
        )?,
        battery_level: args
            .int("battery_level", 0, StatusBarOverride::BATTERY_LEVEL_MAX)?
            .map(|level| level as u8),
    };
    if given.is_empty() && !clean {
        return Err(ToolFailure::Invalid(format!(
            "{}: give at least one field, or \"clean\": true for the 9:41 preset; clear_status_bar removes every override.",
            args.tool
        )));
    }
    if !clean {
        return Ok(given);
    }
    // The preset, with each field given in its place.
    let preset = StatusBarOverride::clean();
    Ok(StatusBarOverride {
        time: given.time.or(preset.time),
        data_network: given.data_network.or(preset.data_network),
        wifi_mode: given.wifi_mode.or(preset.wifi_mode),
        wifi_bars: given.wifi_bars.or(preset.wifi_bars),
        cellular_mode: given.cellular_mode.or(preset.cellular_mode),
        cellular_bars: given.cellular_bars.or(preset.cellular_bars),
        operator_name: given.operator_name.or(preset.operator_name),
        battery_state: given.battery_state.or(preset.battery_state),
        battery_level: given.battery_level.or(preset.battery_level),
    })
}

// MARK: Running

/// A device that cannot do an action says so in a sentence; other failures pass through.
fn device_failure(
    error: DeviceError,
    device: &DeviceDescriptor,
    call: &AppActionsCall,
) -> ToolFailure {
    match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(unsupported_sentence(device, call)),
        other => ToolFailure::from(other),
    }
}

fn unsupported_sentence(device: &DeviceDescriptor, call: &AppActionsCall) -> String {
    let name = &device.name;
    match call {
        AppActionsCall::SendPush { .. } => {
            format!(
                "Push notifications can be sent to simulators only, and {name} does not support them."
            )
        }
        AppActionsCall::SetPermission { .. } => {
            format!(
                "App permissions can be changed on simulators only, and {name} does not support it."
            )
        }
        AppActionsCall::SetStatusBar(_) | AppActionsCall::ClearStatusBar => {
            format!(
                "The status bar can be overridden on simulators only, and {name} does not support it."
            )
        }
        AppActionsCall::ResetKeychain => {
            format!("The keychain can be reset on simulators only, and {name} does not support it.")
        }
    }
}

fn permission_phrase(service: PrivacyService) -> String {
    match service {
        PrivacyService::All => "every permission".into(),
        other => format!("the {} permission", other.as_str()),
    }
}

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &AppActionsCall,
) -> Result<ToolOutput, ToolFailure> {
    let fail = |error| device_failure(error, device, call);
    let name = &device.name;
    match call {
        AppActionsCall::SendPush { payload, bundle_id } => {
            session
                .send_push_notification(payload, bundle_id)
                .await
                .map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Sent a push notification ({} bytes) to {bundle_id} on {name}. The app shows a banner only when it has permission to notify.",
                payload.len()
            )))
        }
        AppActionsCall::SetPermission {
            change,
            service,
            bundle_id,
        } => {
            session
                .change_permission(*change, *service, bundle_id.as_deref())
                .await
                .map_err(fail)?;
            let what = permission_phrase(*service);
            let who = match bundle_id {
                Some(bundle_id) => format!("{bundle_id} on {name}"),
                None => format!("every app on {name}"),
            };
            let done = match change {
                PermissionChange::Grant => format!("Granted {what} to {who}."),
                PermissionChange::Revoke => format!("Revoked {what} from {who}."),
                PermissionChange::Reset => {
                    format!("Reset {what} of {who}; the app asks again when it next needs it.")
                }
            };
            Ok(ToolOutput::text(format!(
                "{done} The device may have quit the app; launch it again before checking."
            )))
        }
        AppActionsCall::SetStatusBar(status_bar) => {
            session
                .set_status_bar_override(Some(status_bar))
                .await
                .map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Set the status bar of {name}: {}. Anything not listed shows the real value; clear_status_bar removes the override.",
                status_bar.describe()
            )))
        }
        AppActionsCall::ClearStatusBar => {
            session.set_status_bar_override(None).await.map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Removed every status bar override of {name}; it shows the real time, signal and battery."
            )))
        }
        AppActionsCall::ResetKeychain => {
            session.reset_keychain().await.map_err(fail)?;
            Ok(ToolOutput::text(format!(
                "Reset the keychain of {name}. Every app on it has lost the passwords and tokens it saved; a certificate it trusted may need trusting again."
            )))
        }
    }
}

/// Where this Mac keeps its time zones, one file per identifier.
const ZONE_FOLDER: &str = "/usr/share/zoneinfo";

/// True for an identifier this Mac knows. An app started with one it does not know keeps the
/// device's own zone without saying so, so such a name is refused here.
fn is_time_zone(name: &str) -> bool {
    let well_formed = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'));
    if !well_formed {
        return false;
    }
    let folder = std::path::Path::new(ZONE_FOLDER);
    // Without the folder there is nothing to check against; the form has to do.
    !folder.is_dir() || folder.join(name).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    use crate::tools::call::{ParsedCall, ToolCall};
    #[test]
    fn only_time_zones_this_mac_knows_are_accepted() {
        assert!(is_time_zone("Asia/Tokyo"));
        assert!(is_time_zone("America/Argentina/Buenos_Aires"));
        assert!(is_time_zone("UTC"));
        // Well formed, but no such zone: the app would keep the device's own.
        assert!(!is_time_zone("Mars/Olympus"));
        assert!(!is_time_zone("Asia"));
        assert!(!is_time_zone("../etc/passwd"));
        assert!(!is_time_zone(""));
    }

    fn parse(tool: &str, args: Value) -> Result<ToolCall, String> {
        ParsedCall::parse(
            Tool::from_name(tool).unwrap(),
            args.as_object().unwrap(),
            Path::new("/Users/test"),
        )
        .map(|parsed| parsed.call)
        .map_err(|e| e.to_string())
    }

    fn action(tool: &str, args: Value) -> Result<AppActionsCall, String> {
        match parse(tool, args)? {
            ToolCall::AppActions(call) => Ok(call),
            other => panic!("{other:?}"),
        }
    }

    fn status_bar(args: Value) -> Result<StatusBarOverride, String> {
        match action("set_status_bar", args)? {
            AppActionsCall::SetStatusBar(status_bar) => Ok(status_bar),
            other => panic!("{other:?}"),
        }
    }

    // MARK: send_push_notification

    #[test]
    fn a_push_payload_is_sent_compact_to_the_named_app() {
        let call = action(
            "send_push_notification",
            json!({"payload": {"aps": {"alert": "Hi", "badge": 2}}, "bundle_id": " com.example.Notes "}),
        )
        .unwrap();
        assert_eq!(
            call,
            AppActionsCall::SendPush {
                payload: br#"{"aps":{"alert":"Hi","badge":2}}"#.to_vec(),
                bundle_id: "com.example.Notes".into(),
            }
        );
    }

    #[test]
    fn a_push_takes_the_app_from_the_payload_when_bundle_id_is_missing() {
        let payload =
            json!({"aps": {"alert": "Hi"}, "Simulator Target Bundle": "com.example.Notes"});
        match action(
            "send_push_notification",
            json!({"payload": payload.clone()}),
        )
        .unwrap()
        {
            AppActionsCall::SendPush { bundle_id, payload } => {
                assert_eq!(bundle_id, "com.example.Notes");
                // The key stays in the payload: the device's tool reads it too.
                assert!(
                    String::from_utf8(payload)
                        .unwrap()
                        .contains("Simulator Target Bundle")
                );
            }
            other => panic!("{other:?}"),
        }
        // `bundle_id` wins when both are given.
        match action(
            "send_push_notification",
            json!({"payload": payload, "bundle_id": "com.example.Other"}),
        )
        .unwrap()
        {
            AppActionsCall::SendPush { bundle_id, .. } => {
                assert_eq!(bundle_id, "com.example.Other")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_push_payload_given_as_text_is_read_as_json() {
        let call = action(
            "send_push_notification",
            json!({"payload": "{\"aps\": {\"alert\": \"Hi\"}}", "bundle_id": "com.example.Notes"}),
        )
        .unwrap();
        assert!(
            matches!(call, AppActionsCall::SendPush { payload, .. } if payload == br#"{"aps":{"alert":"Hi"}}"#)
        );
    }

    #[test]
    fn bad_pushes_are_refused_with_the_reason() {
        let app = "com.example.Notes";
        assert_eq!(
            action("send_push_notification", json!({"bundle_id": app})).unwrap_err(),
            "send_push_notification: \"payload\" is required."
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": [1], "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" must be a JSON object, starting with { and ending with }."
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": 7, "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" must be a JSON object, starting with { and ending with }."
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": "not json", "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" must be a JSON object, starting with { and ending with }."
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": {"alert": "Hi"}, "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" needs an \"aps\" object at the top level."
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": {"aps": "Hi"}, "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" needs an \"aps\" object at the top level."
        );
        let big = json!({"aps": {}, "x": "a".repeat(PUSH_MAXIMUM_SIZE)});
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": big, "bundle_id": app})
            )
            .unwrap_err(),
            "send_push_notification: \"payload\" is 4113 bytes; a push notification can carry at most 4096."
        );
        let expected = "send_push_notification: name the app: give \"bundle_id\", or put its bundle id in the payload under \"Simulator Target Bundle\".";
        assert_eq!(
            action("send_push_notification", json!({"payload": {"aps": {}}})).unwrap_err(),
            expected
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": {"aps": {}, "Simulator Target Bundle": " "}, "bundle_id": ""})
            )
            .unwrap_err(),
            expected
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": {"aps": {}}, "bundle_id": 3})
            )
            .unwrap_err(),
            "send_push_notification: \"bundle_id\" must be a string."
        );
    }

    // MARK: set_app_permission

    #[test]
    fn permissions_parse_each_action_and_service() {
        for service in PrivacyService::ALL {
            assert_eq!(
                action(
                    "set_app_permission",
                    json!({"action": "grant", "service": service.as_str(), "bundle_id": "com.example.Notes"})
                )
                .unwrap(),
                AppActionsCall::SetPermission {
                    change: PermissionChange::Grant,
                    service,
                    bundle_id: Some("com.example.Notes".into()),
                }
            );
        }
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "Revoke", "service": "Location-Always", "bundle_id": "a.b"})
            )
            .unwrap(),
            AppActionsCall::SetPermission {
                change: PermissionChange::Revoke,
                service: PrivacyService::LocationAlways,
                bundle_id: Some("a.b".into()),
            }
        );
        // Reset may leave the app out: it means every app.
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "reset", "service": "all"})
            )
            .unwrap(),
            AppActionsCall::SetPermission {
                change: PermissionChange::Reset,
                service: PrivacyService::All,
                bundle_id: None,
            }
        );
    }

    #[test]
    fn bad_permission_calls_are_refused_with_the_reason() {
        for action_name in ["grant", "revoke"] {
            assert_eq!(
                action(
                    "set_app_permission",
                    json!({"action": action_name, "service": "photos"})
                )
                .unwrap_err(),
                format!(
                    "set_app_permission: \"bundle_id\" is required to {action_name}; only reset may leave it out, to reset every app."
                )
            );
        }
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "grant", "service": "photos", "bundle_id": "  "})
            )
            .unwrap_err(),
            "set_app_permission: \"bundle_id\" is required to grant; only reset may leave it out, to reset every app."
        );
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "allow", "service": "photos", "bundle_id": "a.b"})
            )
            .unwrap_err(),
            "set_app_permission: \"action\" must be one of \"grant\", \"revoke\", \"reset\"."
        );
        assert!(
            action("set_app_permission", json!({"action": "grant", "service": "unknown", "bundle_id": "a.b"}))
                .unwrap_err()
                .starts_with("set_app_permission: \"service\" must be one of \"all\", \"calendar\", \"contacts-limited\"")
        );
        assert_eq!(
            action("set_app_permission", json!({"service": "photos"})).unwrap_err(),
            "set_app_permission: \"action\" is required."
        );
        assert_eq!(
            action("set_app_permission", json!({"action": "reset"})).unwrap_err(),
            "set_app_permission: \"service\" is required."
        );
    }

    // MARK: set_status_bar

    #[test]
    fn a_status_bar_sets_exactly_the_fields_given() {
        assert_eq!(
            status_bar(json!({"time": " 9:41 "})).unwrap(),
            StatusBarOverride {
                time: Some("9:41".into()),
                ..Default::default()
            }
        );
        assert_eq!(
            status_bar(json!({
                "time": "10:09", "data_network": "5G+", "wifi_mode": "active", "wifi_bars": 2,
                "cellular_mode": "notSupported", "cellular_bars": 0, "operator_name": "",
                "battery_state": "charging", "battery_level": 20
            }))
            .unwrap(),
            StatusBarOverride {
                time: Some("10:09".into()),
                data_network: Some(DataNetwork::FiveGPlus),
                wifi_mode: Some(WifiMode::Active),
                wifi_bars: Some(2),
                cellular_mode: Some(CellularMode::NotSupported),
                cellular_bars: Some(0),
                operator_name: Some(String::new()),
                battery_state: Some(BatteryState::Charging),
                battery_level: Some(20),
            }
        );
        // Whole numbers sent as text are fine, like every number argument.
        assert_eq!(
            status_bar(json!({"battery_level": "50"}))
                .unwrap()
                .battery_level,
            Some(50)
        );
    }

    #[test]
    fn clean_starts_from_the_preset_and_given_fields_replace_it() {
        assert_eq!(
            status_bar(json!({"clean": true})).unwrap(),
            StatusBarOverride::clean()
        );
        let custom = status_bar(
            json!({"clean": true, "time": "7:00", "battery_level": 55, "operator_name": "Tether"}),
        )
        .unwrap();
        assert_eq!(custom.time.as_deref(), Some("7:00"));
        assert_eq!(custom.battery_level, Some(55));
        assert_eq!(custom.operator_name.as_deref(), Some("Tether"));
        // The rest is the preset's.
        assert_eq!(custom.wifi_bars, Some(3));
        assert_eq!(custom.battery_state, Some(BatteryState::Charged));
        // `clean: false` is not a field.
        assert_eq!(
            status_bar(json!({"clean": false, "time": "1:00"})).unwrap(),
            StatusBarOverride {
                time: Some("1:00".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_status_bar_with_nothing_to_set_points_at_clear_status_bar() {
        let expected = "set_status_bar: give at least one field, or \"clean\": true for the 9:41 preset; clear_status_bar removes every override.";
        assert_eq!(status_bar(json!({})).unwrap_err(), expected);
        assert_eq!(status_bar(json!({"clean": false})).unwrap_err(), expected);
    }

    #[test]
    fn out_of_range_status_bar_numbers_are_refused_with_the_range() {
        assert_eq!(
            status_bar(json!({"wifi_bars": 4})).unwrap_err(),
            "set_status_bar: \"wifi_bars\" must be a whole number from 0 to 3."
        );
        assert_eq!(
            status_bar(json!({"wifi_bars": -1})).unwrap_err(),
            "set_status_bar: \"wifi_bars\" must be a whole number from 0 to 3."
        );
        assert_eq!(
            status_bar(json!({"cellular_bars": 5})).unwrap_err(),
            "set_status_bar: \"cellular_bars\" must be a whole number from 0 to 4."
        );
        assert_eq!(
            status_bar(json!({"battery_level": 101})).unwrap_err(),
            "set_status_bar: \"battery_level\" must be a whole number from 0 to 100."
        );
        assert_eq!(
            status_bar(json!({"battery_level": 50.5})).unwrap_err(),
            "set_status_bar: \"battery_level\" must be a whole number from 0 to 100."
        );
        assert_eq!(
            status_bar(json!({"battery_level": "full"})).unwrap_err(),
            "set_status_bar: \"battery_level\" must be a number."
        );
    }

    #[test]
    fn status_bar_words_and_the_time_are_checked() {
        assert_eq!(
            status_bar(json!({"data_network": "6g"})).unwrap_err(),
            "set_status_bar: \"data_network\" must be one of \"hide\", \"wifi\", \"3g\", \"4g\", \"lte\", \"lte-a\", \"lte+\", \"5g\", \"5g+\", \"5g-uwb\", \"5g-uc\"."
        );
        assert_eq!(
            status_bar(json!({"wifi_mode": "on"})).unwrap_err(),
            "set_status_bar: \"wifi_mode\" must be one of \"searching\", \"failed\", \"active\"."
        );
        assert_eq!(
            status_bar(json!({"cellular_mode": "off"})).unwrap_err(),
            "set_status_bar: \"cellular_mode\" must be one of \"notSupported\", \"searching\", \"failed\", \"active\"."
        );
        assert_eq!(
            status_bar(json!({"battery_state": "full"})).unwrap_err(),
            "set_status_bar: \"battery_state\" must be one of \"charging\", \"charged\", \"discharging\"."
        );
        assert_eq!(
            status_bar(json!({"time": "   "})).unwrap_err(),
            "set_status_bar: \"time\" must be a time such as \"9:41\"."
        );
        assert_eq!(
            status_bar(json!({"time": 941})).unwrap_err(),
            "set_status_bar: \"time\" must be a string."
        );
    }

    // MARK: The rest

    #[test]
    fn clear_status_bar_and_reset_keychain_take_no_arguments() {
        assert_eq!(
            action("clear_status_bar", json!({})).unwrap(),
            AppActionsCall::ClearStatusBar
        );
        assert_eq!(
            action("reset_keychain", json!({"device": "Fake iPhone"})).unwrap(),
            AppActionsCall::ResetKeychain
        );
    }

    #[test]
    fn only_the_keychain_reset_asks_first() {
        let (title, detail, what) = AppActionsCall::ResetKeychain
            .approval("Claude Code", "Fake iPhone")
            .unwrap();
        assert_eq!(title, "Reset the keychain of Fake iPhone?");
        assert!(detail.contains("Claude Code") && detail.contains("passwords and tokens"));
        assert_eq!(what, "reset the keychain");
        for call in [
            AppActionsCall::ClearStatusBar,
            AppActionsCall::SetStatusBar(StatusBarOverride::clean()),
        ] {
            assert_eq!(call.approval("a", "b"), None);
        }
    }

    #[test]
    fn summaries_name_the_app_and_the_action() {
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "grant", "service": "photos", "bundle_id": "a.b"})
            )
            .unwrap()
            .summary(),
            "Grant photos for a.b"
        );
        assert_eq!(
            action(
                "set_app_permission",
                json!({"action": "reset", "service": "all"})
            )
            .unwrap()
            .summary(),
            "Reset all for every app"
        );
        assert_eq!(
            action(
                "send_push_notification",
                json!({"payload": {"aps": {}}, "bundle_id": "a.b"})
            )
            .unwrap()
            .summary(),
            "Send a push notification to a.b"
        );
    }

    // MARK: launch_app

    fn launch(args: Value) -> Result<(Vec<String>, LaunchOverrides), String> {
        match parse("launch_app", args)? {
            ToolCall::LaunchApp {
                arguments,
                overrides,
                ..
            } => Ok((arguments, overrides)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn launch_app_takes_a_language_a_region_and_a_time_zone() {
        let (arguments, overrides) = launch(json!({
            "bundle_id": "com.example.Notes", "arguments": ["-x"],
            "language": " zh-Hans ", "locale": "zh_CN", "time_zone": "Asia/Shanghai"
        }))
        .unwrap();
        assert_eq!(arguments, ["-x"]);
        assert_eq!(
            overrides,
            LaunchOverrides {
                language: Some("zh-Hans".into()),
                locale: Some("zh_CN".into()),
                time_zone: Some("Asia/Shanghai".into()),
            }
        );
        let (_, none) = launch(json!({"bundle_id": "a.b", "language": " ", "locale": ""})).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn launch_overrides_are_checked_for_their_shape() {
        assert_eq!(
            launch(json!({"bundle_id": "a.b", "language": "fr, de"})).unwrap_err(),
            "launch_app: \"language\" must be a language tag such as \"fr\" or \"zh-Hans\"."
        );
        assert_eq!(
            launch(json!({"bundle_id": "a.b", "language": "(fr)"})).unwrap_err(),
            "launch_app: \"language\" must be a language tag such as \"fr\" or \"zh-Hans\"."
        );
        assert_eq!(
            launch(json!({"bundle_id": "a.b", "locale": "fr FR"})).unwrap_err(),
            "launch_app: \"locale\" must be a locale identifier such as \"fr_FR\"."
        );
        assert_eq!(
            launch(json!({"bundle_id": "a.b", "language": 3})).unwrap_err(),
            "launch_app: \"language\" must be a string."
        );
        // TIME ZONE
        assert_eq!(
            launch(json!({"bundle_id": "a.b", "time_zone": "Europe Paris"})).unwrap_err(),
            "launch_app: \"time_zone\" must be a time zone identifier such as \"Europe/Paris\"."
        );
        assert!(launch(json!({"bundle_id": "a.b", "time_zone": "Etc/GMT+5"})).is_ok());
    }

    #[test]
    fn the_launch_properties_are_in_the_schema() {
        let schema = Tool::LaunchApp.input_schema();
        for key in ["language", "locale", "time_zone"] {
            assert_eq!(schema["properties"][key]["type"], "string", "{key}");
        }
        // A bundle id or a name is needed; which one is checked when the call is parsed.
        assert!(schema.get("required").is_none());
    }
}
