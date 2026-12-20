//! `get_alert` and `handle_alert`: read the permission prompt or alert on a device's screen, and
//! answer it by tapping one of its buttons.
//!
//! The host recognises prompts in the accessibility tree and taps; this module decides what an
//! agent may do with them. A prompt that only the person holding the device can answer (a Face ID
//! or Touch ID scan, the passcode, an Apple Account sign-in, a purchase) is never answered: the
//! host refuses it, and so does this module, from the record the host returned, so a host that
//! forgot could not answer it either. Answering is a tap, which needs no approval; it takes the
//! device's turn like every tool that sends input.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::catalog::Tool;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::device::current_cancellation;
use crate::model::{DeviceDescriptor, DeviceKind, DevicePlatform};
use crate::prompts::{Prompt, PromptAnswer, PromptButton, PromptError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertCall {
    /// `get_alert`.
    Get,
    /// `handle_alert`, with the `action` as the agent wrote it.
    Handle { action: String },
}

impl AlertCall {
    pub fn tool(&self) -> Tool {
        match self {
            Self::Get => Tool::GetAlert,
            Self::Handle { .. } => Tool::HandleAlert,
        }
    }
}

// MARK: Catalog entries

impl Tool {
    /// The alert tools, offered only when the host can read prompts.
    pub fn is_alert(self) -> bool {
        matches!(self, Self::GetAlert | Self::HandleAlert)
    }
}

/// Apple sessions expose alerts and permission prompts. Android sessions expose system
/// permission prompts. The host checks whether the connected session can read its UI tree.
pub fn supports(device: &DeviceDescriptor) -> bool {
    device.platform == DevicePlatform::Android || device.kind != DeviceKind::Emulator
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::GetAlert => "get_alert",
        Tool::HandleAlert => "handle_alert",
        other => unreachable!("{other:?} is not an alert tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::GetAlert => "Get alert",
        Tool::HandleAlert => "Handle alert",
        other => unreachable!("{other:?} is not an alert tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::GetAlert => {
            "Read the system prompt or app alert on the device's screen, if there is one: its kind (permission, appAlert, appActionSheet, openInApp, allowPaste, vpn, profile, systemAlert, or one that needs the person: biometric, passcode, appleAccount, purchase), the permission it asks for (location, camera, photos, notifications, contacts and so on), the app, the title and message, each button with its label, role (allow, allowOnce, allowWhileUsing, allowFullAccess, limitAccess, dontAllow, ok, cancel, open, continue, signIn, delete, other) and whether it is enabled, and needs_person. Use it after an action that may raise a permission prompt, and whenever something you did not open covers the screen, before tapping alert buttons by coordinates. Says so when there is none. handle_alert refuses prompts with needs_person true: ask the person holding the device with request_user. Android emulators and devices support system permission prompts only. iOS-family simulators and devices also support other alerts."
        }
        Tool::HandleAlert => {
            "Answer the permission prompt, system prompt or app alert on the device's screen by tapping one of its buttons, and confirm that it went away; the result names the button tapped and the next prompt, if any (Contacts asks twice). action is accept, dismiss, a button role's name (allowOnce, dontAllow, cancel and so on) or a button's label, as get_alert shows them. accept picks the button that grants or goes ahead (for location, Allow While Using App rather than Allow Once) and dismiss the one that refuses or backs out. When no single button fits, the error lists them; pass a label or role. Use it instead of tapping alert buttons by coordinates. It never answers a prompt with needs_person true (Face ID, Touch ID, the passcode, an Apple Account sign-in, a purchase): ask the person holding the device with request_user. Takes the device's turn like tap and needs no approval. Android emulators and devices support system permission prompts only. iOS-family simulators and devices also support other alerts."
        }
        other => unreachable!("{other:?} is not an alert tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    let mut required: Vec<&str> = Vec::new();
    if tool == Tool::HandleAlert {
        required.push("action");
        properties.insert(
            "action".into(),
            json!({"type": "string", "description": "How to answer: \"accept\" (the button that grants or goes ahead), \"dismiss\" (the one that refuses or backs out), a button role's name such as \"allowOnce\" or \"dontAllow\", or a button's label such as \"Don't Save\" (matched ignoring case and the kind of apostrophe, then as the start of one label). get_alert lists the buttons."}),
        );
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), json!(required));
    }
    schema
}

// MARK: Arguments

pub fn parse(tool: Tool, args: &Args) -> Result<AlertCall, ToolFailure> {
    match tool {
        Tool::GetAlert => Ok(AlertCall::Get),
        Tool::HandleAlert => {
            let action = args.required_string("action")?;
            let action = action.trim();
            if action.is_empty() {
                return Err(args.required_error("action"));
            }
            Ok(AlertCall::Handle {
                action: action.to_owned(),
            })
        }
        other => unreachable!("{other:?} is not an alert tool"),
    }
}

/// The activity line while the call runs.
pub fn summary(call: &AlertCall) -> String {
    match call {
        AlertCall::Get => "Read the alert".into(),
        AlertCall::Handle { action } => format!("Answer the alert with “{action}”"),
    }
}

// MARK: Wording

/// "Location" for `location`, "Photos (add only)" for `photosAddOnly`; the raw name when unknown.
fn permission_name(raw: &str) -> String {
    match raw {
        "location" => "Location",
        "locationAlways" => "Location (always)",
        "notifications" => "Notifications",
        "criticalAlerts" => "Critical alerts",
        "camera" => "Camera",
        "microphone" => "Microphone",
        "photos" => "Photos",
        "photosAddOnly" => "Photos (add only)",
        "contacts" => "Contacts",
        "calendars" => "Calendars",
        "reminders" => "Reminders",
        "tracking" => "Tracking",
        "localNetwork" => "Local network",
        "bluetooth" => "Bluetooth",
        "speechRecognition" => "Speech recognition",
        "mediaLibrary" => "Media library",
        "motion" => "Motion",
        "health" => "Health",
        "homeData" => "Home data",
        "faceID" => "Face ID",
        "siri" => "Siri",
        "nearbyInteraction" => "Nearby interaction",
        "focus" => "Focus",
        "phone" => "Phone",
        "callLog" => "Call log",
        "sms" => "SMS",
        "storage" => "Storage",
        "bodySensors" => "Body sensors",
        other => return other.to_owned(),
    }
    .to_owned()
}

/// What a kind of prompt is called in a sentence.
fn kind_name(kind: &str) -> &str {
    match kind {
        "permission" => "permission prompt",
        "biometric" => "Face ID or Touch ID scan",
        "passcode" => "passcode prompt",
        "appleAccount" => "Apple Account sign-in",
        "purchase" => "purchase",
        "allowPaste" => "paste prompt",
        "vpn" => "VPN prompt",
        "profile" => "profile prompt",
        "openInApp" => "Open in app prompt",
        "appAlert" => "alert",
        "appActionSheet" => "action sheet",
        "systemAlert" => "system alert",
        other => other,
    }
}

/// What the prompt is about, for the activity line: the permission, else the title, else its kind.
fn subject(prompt: &Prompt) -> String {
    if let Some(permission) = prompt
        .permission
        .as_deref()
        .filter(|_| prompt.kind == "permission")
    {
        return permission_name(permission);
    }
    match prompt.title.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(title) => format!("“{}”", title.trim()),
        None => kind_name(&prompt.kind).to_owned(),
    }
}

/// "the location permission prompt for "Fixture"".
fn describe(prompt: &Prompt) -> String {
    let what = match prompt
        .permission
        .as_deref()
        .filter(|_| prompt.kind == "permission")
    {
        Some(permission) => format!(
            "the {} permission prompt",
            permission_name(permission).to_lowercase()
        ),
        None => format!("the {}", kind_name(&prompt.kind)),
    };
    match prompt.app.as_deref().filter(|a| !a.is_empty()) {
        Some(app) => format!("{what} for \"{app}\""),
        None => what,
    }
}

fn button_line(button: &PromptButton) -> String {
    let disabled = if button.enabled { "" } else { ", disabled" };
    format!("\"{}\" (role {}{disabled})", button.label, button.role)
}

fn button_list(prompt: &Prompt) -> String {
    prompt
        .buttons
        .iter()
        .map(button_line)
        .collect::<Vec<_>>()
        .join(", ")
}

const REQUEST_USER_HINT: &str =
    "Use request_user to ask them to answer it, then call get_alert to check that it is gone.";

/// The prompt as `get_alert` shows it.
pub fn format_prompt(prompt: &Prompt, device: &str) -> String {
    let mut lines = vec![format!("{} on {device}.", capitalise(&describe(prompt)))];
    lines.push(format!("kind: {}", prompt.kind));
    if let Some(permission) = &prompt.permission {
        lines.push(format!("permission: {permission}"));
    }
    if let Some(app) = prompt.app.as_deref().filter(|a| !a.is_empty()) {
        lines.push(format!("app: {app}"));
    }
    if let Some(title) = prompt.title.as_deref().filter(|t| !t.is_empty()) {
        lines.push(format!("title: {title}"));
    }
    if let Some(message) = prompt.message.as_deref().filter(|m| !m.is_empty()) {
        lines.push(format!("message: {message}"));
    }
    if prompt.buttons.is_empty() {
        lines.push("buttons: none found".into());
    } else {
        lines.push("buttons:".into());
        lines.extend(
            prompt
                .buttons
                .iter()
                .map(|b| format!("- {}", button_line(b))),
        );
    }
    lines.push(format!("needs_person: {}", prompt.needs_person));
    lines.push(if prompt.needs_person {
        format!(
            "Only the person holding the device can answer this; handle_alert will refuse it. {REQUEST_USER_HINT}"
        )
    } else {
        "Answer it with handle_alert: action accept, dismiss, a button role or a button label."
            .into()
    });
    lines.join("\n")
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn answered(answer: &PromptAnswer, device: &str) -> ToolOutput {
    let tapped = format!("\"{}\" (role {})", answer.button.label, answer.button.role);
    let mut text = format!(
        "Answered {} on {device} by tapping {tapped}.",
        describe(&answer.prompt)
    );
    match &answer.next {
        None => text.push_str(" The prompt is gone."),
        Some(next) => {
            text.push_str(" Another prompt showed next:\n");
            text.push_str(&format_prompt(next, device));
        }
    }
    ToolOutput::text(text).with_summary(format!(
        "Answered “{}” on {}",
        answer.button.label,
        subject(&answer.prompt)
    ))
}

fn refusal(prompt: &Prompt, device: &str) -> ToolFailure {
    ToolFailure::Failed(format!(
        "The {} on {device} needs the person holding the device; Tether does not answer it for them. {REQUEST_USER_HINT}",
        kind_name(&prompt.kind)
    ))
}

fn failure(error: PromptError, device: &str) -> ToolFailure {
    match error {
        PromptError::Cancelled => ToolFailure::Cancelled,
        PromptError::NoPrompt => no_prompt(device),
        PromptError::NeedsPerson(prompt) => refusal(&prompt, device),
        PromptError::NoMatchingButton { choice, prompt } => ToolFailure::Failed(format!(
            "No button of {} fits \"{choice}\". Buttons: {}. Pass accept, dismiss, one of these roles or one of these labels as action.",
            describe(&prompt),
            button_list(&prompt)
        )),
        PromptError::Ambiguous { choice, prompt } => ToolFailure::Failed(format!(
            "More than one button of {} could be \"{choice}\". Buttons: {}. Pass the label or role of the one you mean as action.",
            describe(&prompt),
            button_list(&prompt)
        )),
        PromptError::StillShowing(prompt) => ToolFailure::Failed(format!(
            "{} on {device} is still on screen after the tap. Call get_alert to read it now, then answer with another button's label or role, or look at the screen with describe_ui.",
            capitalise(&describe(&prompt))
        )),
        PromptError::Unsupported(message) | PromptError::Failed(message) => {
            ToolFailure::Failed(message)
        }
    }
}

fn no_prompt(device: &str) -> ToolFailure {
    ToolFailure::Failed(format!(
        "No prompt or alert is on screen on {device}. get_alert reads the current one and describe_ui shows the whole screen."
    ))
}

// MARK: Running

/// Awaits a host call unless the tool call is cancelled first.
async fn guarded<T>(
    future: impl Future<Output = Result<T, PromptError>>,
    device: &str,
) -> Result<T, ToolFailure> {
    let result = match current_cancellation() {
        Some(token) => tokio::select! {
            result = future => result,
            _ = token.cancelled() => return Err(ToolFailure::Cancelled),
        },
        None => future.await,
    };
    result.map_err(|error| failure(error, device))
}

/// Reads the prompt on the device's screen, and for `handle_alert` answers it. `before_answer`
/// asks the device's holder again between the read and the answer, which is input to the device
/// (see `Executor::before_input`): a person may have taken the device during the read.
pub async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &AlertCall,
    before_answer: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    tapped: impl FnOnce(),
) -> Result<ToolOutput, ToolFailure> {
    let Some(prompts) = host.prompts.as_deref() else {
        return Err(ToolFailure::Failed(
            "Reading and answering alerts is not available in this build of Tether.".into(),
        ));
    };
    let shown = &device.name;
    let Some(prompt) = guarded(prompts.current(&device.id), shown).await? else {
        let message = if device.platform == DevicePlatform::Android {
            format!(
                "No system permission prompt was found on {shown}. Use describe_ui to check for other dialogs."
            )
        } else {
            format!("No prompt or alert is on screen on {shown}.")
        };
        return match call {
            AlertCall::Get => Ok(ToolOutput::text(message).with_summary("No alert on screen")),
            AlertCall::Handle { .. } if device.platform == DevicePlatform::Android => {
                Err(ToolFailure::Failed(message))
            }
            AlertCall::Handle { .. } => Err(no_prompt(shown)),
        };
    };
    match call {
        AlertCall::Get => Ok(ToolOutput::text(format_prompt(&prompt, shown))
            .with_summary(format!("Read the alert: {}", subject(&prompt)))),
        AlertCall::Handle { action } => {
            // Decided here as well as by the host: a prompt for the person is never answered, even
            // by a host that would have tapped it.
            if prompt.needs_person {
                return Err(refusal(&prompt, shown));
            }
            before_answer().await?;
            let answer = guarded(
                async {
                    let result = prompts.answer(&device.id, action).await;
                    // StillShowing is a failed confirmation after a delivered tap.
                    if matches!(result, Ok(_) | Err(PromptError::StillShowing(_))) {
                        tapped();
                    }
                    result
                },
                shown,
            )
            .await?;
            Ok(answered(&answer, shown))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(label: &str, role: &str) -> PromptButton {
        PromptButton {
            label: label.into(),
            role: role.into(),
            enabled: true,
        }
    }

    fn location() -> Prompt {
        Prompt {
            kind: "permission".into(),
            permission: Some("location".into()),
            app: Some("Fixture".into()),
            title: Some("Allow “Fixture” to use your location?".into()),
            message: None,
            buttons: vec![
                button("Allow Once", "allowOnce"),
                button("Don't Allow", "dontAllow"),
            ],
            needs_person: false,
        }
    }

    fn args(value: &Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn handle_alert_needs_an_action_and_get_alert_takes_none() {
        let empty = Map::new();
        let none = Args::new("get_alert", &empty);
        assert_eq!(parse(Tool::GetAlert, &none), Ok(AlertCall::Get));
        let missing = Args::new("handle_alert", &empty);
        assert!(matches!(
            parse(Tool::HandleAlert, &missing),
            Err(ToolFailure::Invalid(m)) if m == "handle_alert: \"action\" is required."
        ));
        let blank = args(&json!({"action": "   "}));
        assert!(parse(Tool::HandleAlert, &Args::new("handle_alert", &blank)).is_err());
        let given = args(&json!({"action": " Don't Save "}));
        assert_eq!(
            parse(Tool::HandleAlert, &Args::new("handle_alert", &given)),
            Ok(AlertCall::Handle {
                action: "Don't Save".into()
            })
        );
        let number = args(&json!({"action": 3}));
        assert!(parse(Tool::HandleAlert, &Args::new("handle_alert", &number)).is_err());
    }

    #[test]
    fn schemas_name_the_device_and_require_the_action() {
        let get = input_schema(Tool::GetAlert);
        assert!(get["properties"]["device"].is_object());
        assert!(get.get("required").is_none());
        let handle = input_schema(Tool::HandleAlert);
        assert_eq!(handle["required"], json!(["action"]));
        assert_eq!(handle["properties"]["action"]["type"], "string");
    }

    #[test]
    fn a_prompt_reads_as_labelled_lines() {
        let text = format_prompt(&location(), "Fake iPhone");
        assert_eq!(
            text,
            "The location permission prompt for \"Fixture\" on Fake iPhone.\n\
             kind: permission\n\
             permission: location\n\
             app: Fixture\n\
             title: Allow “Fixture” to use your location?\n\
             buttons:\n\
             - \"Allow Once\" (role allowOnce)\n\
             - \"Don't Allow\" (role dontAllow)\n\
             needs_person: false\n\
             Answer it with handle_alert: action accept, dismiss, a button role or a button label."
        );
    }

    #[test]
    fn a_prompt_for_the_person_says_who_answers_it() {
        let mut prompt = location();
        prompt.kind = "passcode".into();
        prompt.permission = None;
        prompt.buttons.clear();
        prompt.needs_person = true;
        let text = format_prompt(&prompt, "Fake iPhone");
        assert!(text.contains("buttons: none found"), "{text}");
        assert!(text.contains("needs_person: true"), "{text}");
        assert!(text.contains("request_user"), "{text}");
    }

    #[test]
    fn disabled_buttons_are_marked() {
        let mut prompt = location();
        prompt.buttons[0].enabled = false;
        assert!(format_prompt(&prompt, "d").contains("(role allowOnce, disabled)"));
    }

    #[test]
    fn the_activity_line_names_the_button_and_what_it_answered() {
        let answer = PromptAnswer {
            prompt: location(),
            button: button("Allow Once", "allowOnce"),
            next: None,
        };
        let output = answered(&answer, "Fake iPhone");
        assert_eq!(
            output.summary.as_deref(),
            Some("Answered “Allow Once” on Location")
        );
        let mut alert = location();
        alert.kind = "appAlert".into();
        alert.permission = None;
        alert.title = Some("Delete this note?".into());
        let answer = PromptAnswer {
            prompt: alert,
            button: button("Delete", "delete"),
            next: None,
        };
        assert_eq!(
            answered(&answer, "d").summary.as_deref(),
            Some("Answered “Delete” on “Delete this note?”")
        );
        assert_eq!(summary(&AlertCall::Get), "Read the alert");
        assert_eq!(
            summary(&AlertCall::Handle {
                action: "accept".into()
            }),
            "Answer the alert with “accept”"
        );
    }

    #[test]
    fn the_next_prompt_is_shown_after_the_answer() {
        let mut next = location();
        next.kind = "permission".into();
        next.permission = Some("contacts".into());
        let answer = PromptAnswer {
            prompt: location(),
            button: button("Allow Once", "allowOnce"),
            next: Some(next),
        };
        let text = answered(&answer, "d").joined_text();
        assert!(text.contains("Another prompt showed next:"), "{text}");
        assert!(text.contains("permission: contacts"), "{text}");
        assert!(!text.contains("The prompt is gone."), "{text}");
    }

    #[test]
    fn every_error_says_what_to_do_next() {
        let prompt = location();
        let message = |error| match failure(error, "Fake iPhone") {
            ToolFailure::Failed(message) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(failure(PromptError::Cancelled, "d"), ToolFailure::Cancelled);
        assert!(
            message(PromptError::NoPrompt)
                .starts_with("No prompt or alert is on screen on Fake iPhone.")
        );
        let refused = message(PromptError::NeedsPerson(prompt.clone()));
        assert!(
            refused.contains("needs the person") && refused.contains("request_user"),
            "{refused}"
        );
        let none = message(PromptError::NoMatchingButton {
            choice: "Save".into(),
            prompt: prompt.clone(),
        });
        assert!(
            none.contains("\"Save\"")
                && none
                    .contains("\"Allow Once\" (role allowOnce), \"Don't Allow\" (role dontAllow)"),
            "{none}"
        );
        let several = message(PromptError::Ambiguous {
            choice: "accept".into(),
            prompt: prompt.clone(),
        });
        assert!(
            several.contains("More than one button") && several.contains("\"Don't Allow\""),
            "{several}"
        );
        let showing = message(PromptError::StillShowing(prompt));
        assert!(
            showing.contains("still on screen") && showing.contains("get_alert"),
            "{showing}"
        );
        assert_eq!(message(PromptError::Failed("No tree.".into())), "No tree.");
    }
}
