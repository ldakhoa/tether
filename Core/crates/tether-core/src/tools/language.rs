//! `set_device_language`: change the language and region of the whole device.
//!
//! Asks no one, like `set_device_setting`: it changes a reversible setting on a test device, and
//! the result says what it was before, so it can be put back. It takes the device's turn, like the
//! other tools that change the device.
//!
//! `launch_app`'s `language` and `locale` change one launch of one app and leave the device alone;
//! this tool changes the device, so the home screen, Settings and every app launched afterwards
//! follow it. The descriptions say which to use.
//!
//! What has to restart to show the change is the device's business. The report from the device
//! says what it restarted, and the result passes that on, with what an agent has to do itself (an
//! app that is already running on a simulator keeps its language until it is launched again).

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolOutput};
use crate::device::DeviceSession;
use crate::locale::*;
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LanguageCall {
    Set(LocaleRequest),
}

// MARK: Catalog entries

impl Tool {
    pub fn is_language(self) -> bool {
        self == Self::SetDeviceLanguage
    }
}

pub const NAME: &str = "set_device_language";
pub const TITLE: &str = "Change device language";
pub const DESCRIPTION: &str = "Change the language and region of the whole device, to see how an app and the system look in another language and with another region's dates, numbers and currency, and to check right-to-left layouts. Give language (\"fr\"), region (\"FR\") or both, or a locale such as \"fr_FR\" for both; a part you leave out stays as it is. On a simulator the home screen restarts to show it and apps launched afterwards use it, while an app that is already running keeps its old language until launch_app with terminate_running starts it again; the result says what happened. get_device_settings shows the current language and region, so the result of this call can be undone by setting the old ones. To try one language for a single launch of one app and leave the device alone, use launch_app with language or locale instead. Apps show a language only when they are localised for it. Real iPhones and iPads cannot be changed from here.";

pub fn input_schema() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    properties.insert(
        "language".into(),
        json!({"type": "string", "description": "The language as a code: \"fr\", \"de\", \"ja\", \"ar\", \"pt\" or with a script \"zh-Hans\". Leave it out to keep the device's language."}),
    );
    properties.insert(
        "region".into(),
        json!({"type": "string", "description": "The region as a country code: \"FR\", \"BR\", \"JP\". Dates, numbers and currency follow it. Leave it out to keep the device's region."}),
    );
    properties.insert(
        "locale".into(),
        json!({"type": "string", "description": "Language and region together, such as \"fr_FR\" or \"pt-BR\". Use this or language and region, not both."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema
}

// MARK: Parsing

impl LanguageCall {
    pub fn parse(args: &Args) -> Result<Self, ToolFailure> {
        let language = args.non_empty("language")?;
        let region = args.non_empty("region")?;
        let locale = args.non_empty("locale")?;
        let invalid = |problem: String| ToolFailure::Invalid(format!("{}: {problem}", args.tool));
        if let Some(locale) = locale {
            if language.is_some() || region.is_some() {
                return Err(invalid(
                    "give \"locale\", or \"language\" and \"region\", not both.".into(),
                ));
            }
            let locale = parse_locale(&locale).map_err(invalid)?;
            return Ok(Self::Set(LocaleRequest {
                language: Some(locale.language),
                region: locale.region,
            }));
        }
        if language.is_none() && region.is_none() {
            return Err(invalid(
                "give a \"language\" (\"fr\"), a \"region\" (\"FR\") or a \"locale\" (\"fr_FR\")."
                    .into(),
            ));
        }
        Ok(Self::Set(LocaleRequest {
            language: language
                .map(|text| parse_language(&text))
                .transpose()
                .map_err(invalid)?,
            region: region
                .map(|text| parse_region(&text))
                .transpose()
                .map_err(invalid)?,
        }))
    }

    /// The line shown in the activity feed while the call runs.
    pub fn summary(&self) -> String {
        let Self::Set(request) = self;
        match (&request.language, &request.region) {
            (Some(language), Some(region)) => format!("Set the language to {language}-{region}"),
            (Some(language), None) => format!("Set the language to {language}"),
            (None, Some(region)) => format!("Set the region to {region}"),
            (None, None) => "Set the language".into(),
        }
    }
}

// MARK: Running

/// What a device that cannot do it says: which kinds can, and that this one cannot.
pub fn unsupported(device: &DeviceDescriptor) -> ToolFailure {
    ToolFailure::Failed(match device.kind {
        DeviceKind::Physical => format!(
            "The language and region of {} cannot be changed from here: only simulators and Android emulators can.",
            device.name
        ),
        _ => format!(
            "The language and region of {} cannot be changed: it does not support it.",
            device.name
        ),
    })
}

fn failure(error: DeviceError, device: &DeviceDescriptor) -> ToolFailure {
    match error {
        DeviceError::Unsupported(_) => unsupported(device),
        other => ToolFailure::from(other),
    }
}

/// The language and region as `get_device_settings` lists them: `fr (French), FR (France)`.
pub fn describe(locale: &DeviceLocale) -> String {
    format!(
        "language {}, region {}",
        locale.language_text(),
        locale.region_text()
    )
}

pub async fn run(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    call: &LanguageCall,
    executor: &super::exec::Executor<'_>,
) -> Result<ToolOutput, ToolFailure> {
    let LanguageCall::Set(request) = call;
    let name = &device.name;
    let before = match session.locale().await {
        Ok(locale) => Some(locale),
        Err(DeviceError::Unsupported(_)) => return Err(unsupported(device)),
        Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
        // A device that cannot say what it has can still be told.
        Err(_) => None,
    };
    let wanted = request.applied_to(before.as_ref());
    if before.as_ref() == Some(&wanted) {
        return Ok(ToolOutput::text(format!(
            "{name} already uses {}. Nothing was changed.",
            describe(&wanted)
        ))
        .with_summary(format!("{name} already uses {}", wanted.language_tag())));
    }
    executor.before_input(&device.id).await?;
    let change = session
        .set_locale(&wanted)
        .await
        .map_err(|error| failure(error, device))?;

    executor
        .report
        .sent_once("Sent the language or region change.".into());
    let mut text = String::new();
    let language_changed = before
        .as_ref()
        .is_none_or(|b| b.language != wanted.language);
    let region_changed = before.as_ref().is_none_or(|b| b.region != wanted.region);
    text.push_str(&match (language_changed, region_changed) {
        (true, true) => format!(
            "Set the language of {name} to {} and the region to {}.",
            wanted.language_text(),
            wanted.region_text()
        ),
        (true, false) => format!(
            "Set the language of {name} to {}; the region stays {}.",
            wanted.language_text(),
            wanted.region_text()
        ),
        _ => format!(
            "Set the region of {name} to {}; the language stays {}.",
            wanted.region_text(),
            wanted.language_text()
        ),
    });
    if let Some(before) = &before {
        text.push_str(&format!(" It was {}.", describe(before)));
    }
    // Ask the device what it holds now, so the agent hears what really happened.
    match session.locale().await {
        Ok(actual) if actual == wanted => {
            text.push_str(&format!(" The device reports {}.", describe(&actual)));
        }
        Ok(actual) => text.push_str(&format!(
            " The device reports {}, not {}; it may have changed or ignored the request.",
            describe(&actual),
            describe(&wanted)
        )),
        Err(_) => {}
    }
    let language = language_name(&wanted.language).unwrap_or(&wanted.language);
    let mut shown = format!("Apps launched from now on use {language}");
    for what in &change.restarted {
        shown.push_str(&format!("; {what} restarted"));
    }
    shown.push('.');
    text.push(' ');
    text.push_str(&shown);
    if change.running_apps_follow {
        text.push_str(" Apps that are already running switch by themselves.");
    } else {
        text.push_str(
            " Apps that are already running keep their old language until launch_app with terminate_running starts them again.",
        );
    }
    if before.is_some() {
        text.push_str(" Set the old language and region again when you are done.");
    }
    Ok(ToolOutput::text(text).with_summary(format!(
        "Set the language of {name} to {}",
        wanted.language_tag()
    )))
}

/// The lines `get_device_settings` adds: the language and region, or why they are not shown.
pub fn settings_lines(
    device: &DeviceDescriptor,
    locale: Result<DeviceLocale, DeviceError>,
) -> (Vec<String>, Option<String>) {
    match locale {
        Ok(locale) => (
            vec![
                format!("language: {}", locale.language_text()),
                format!("region: {}", locale.region_text()),
            ],
            None,
        ),
        Err(DeviceError::Unsupported(_)) => {
            let reason = match device.kind {
                DeviceKind::Physical => {
                    "only simulators and Android emulators can be changed from here"
                }
                _ => "this device does not support it",
            };
            (
                Vec::new(),
                Some(format!("- language and region: {reason}.")),
            )
        }
        Err(error) => (
            vec![format!("language and region: unknown ({error})")],
            None,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::call::{ParsedCall, ToolCall};
    use serde_json::json;
    use std::path::Path;

    fn parse(value: Value) -> Result<LanguageCall, ToolFailure> {
        let parsed = ParsedCall::parse(
            Tool::SetDeviceLanguage,
            value.as_object().unwrap(),
            Path::new("/home"),
        )?;
        match parsed.call {
            ToolCall::Language(call) => Ok(call),
            other => panic!("{other:?}"),
        }
    }

    fn invalid(value: Value) -> String {
        match parse(value).unwrap_err() {
            ToolFailure::Invalid(message) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_locale_names_both_parts() {
        assert_eq!(
            parse(json!({"locale": "fr_FR"})).unwrap(),
            LanguageCall::Set(LocaleRequest {
                language: Some("fr".into()),
                region: Some("FR".into())
            })
        );
        assert_eq!(
            parse(json!({"locale": "pt-br"})).unwrap().summary(),
            "Set the language to pt-BR"
        );
    }

    #[test]
    fn a_language_or_a_region_alone_is_enough() {
        assert_eq!(
            parse(json!({"language": "FR"})).unwrap(),
            LanguageCall::Set(LocaleRequest {
                language: Some("fr".into()),
                region: None
            })
        );
        assert_eq!(
            parse(json!({"region": "jp"})).unwrap().summary(),
            "Set the region to JP"
        );
        assert_eq!(
            parse(json!({"language": "ja", "region": "JP"}))
                .unwrap()
                .summary(),
            "Set the language to ja-JP"
        );
    }

    #[test]
    fn bad_arguments_are_one_sentence() {
        assert!(invalid(json!({})).contains("give a \"language\""));
        assert!(invalid(json!({"locale": "fr_FR", "language": "de"})).contains("not both"));
        assert!(invalid(json!({"language": "french"})).contains("not a language code"));
        assert!(invalid(json!({"region": "France"})).contains("not a region code"));
        assert!(invalid(json!({"locale": "fr"})).contains("not a locale"));
        assert!(invalid(json!({"language": 5})).contains("must be a string"));
    }

    #[test]
    fn the_schema_and_description_say_when_to_use_which() {
        let schema = input_schema();
        assert!(schema.get("required").is_none());
        let properties = schema["properties"].as_object().unwrap();
        for key in ["device", "language", "region", "locale"] {
            assert!(properties.contains_key(key), "{key}");
        }
        assert!(DESCRIPTION.contains("launch_app"));
        assert!(DESCRIPTION.contains("a part you leave out stays as it is"));
    }
}
