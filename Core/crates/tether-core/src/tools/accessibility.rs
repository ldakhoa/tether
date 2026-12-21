//! `accessibility_audit`: the Accessibility tab's audit, for an agent. Both run
//! [`crate::accessibility::run`].
//!
//! It reads the screen and changes nothing, unless `largest_text` is set: then it switches the
//! device to the largest accessibility text size for a few seconds and back, which, like
//! `set_device_setting`, needs no approval (it only changes how the device looks and is undone
//! straight away) but takes the device's turn so no other agent's input lands meanwhile.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::{ToolFailure, ToolHost, ToolOutput};
use crate::accessibility::{self, AuditOptions, Scope};
use crate::model::{DeviceDescriptor, DeviceError, Rect};
use crate::ui::ElementQuery;
use crate::upright::UprightSession;

pub const NAME: &str = "accessibility_audit";
pub const TITLE: &str = "Accessibility audit";

pub fn description() -> &'static str {
    "Audit the current screen for accessibility problems and say how to fix each. Checks controls without a label or with a code-like label (\"icon_close\", \"btn2\") or one that repeats the role (\"Close button\"); touch targets under 44×44 pt (noting when a larger tappable element holds them); text contrast below WCAG AA (4.5:1, or 3:1 for large text), estimated from the screenshot; unlabeled or decorative images exposed to VoiceOver; and different controls sharing one label. With largest_text it also switches to the largest accessibility text size for a few seconds, reads the screen again and switches back, reporting text pushed past the screen's sides, controls pushed off it, new overlaps, and text that does not grow. Returns issues grouped by severity (error, warning, notice), each with the elements' roles, labels and frames in display points, why it matters and the fix. Use area, label or identifier to audit part of the screen."
}

pub fn input_schema() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    properties.insert(
        "label".into(),
        json!({"type": "string", "description": "Only issues in the element with this accessibility label (and everything inside it); matched ignoring case, then as a substring."}),
    );
    properties.insert(
        "identifier".into(),
        json!({"type": "string", "description": "Only issues in the element with this accessibility identifier (and everything inside it)."}),
    );
    properties.insert(
        "area".into(),
        json!({
            "type": "object",
            "description": "Only issues in this rectangle, in display points from the top-left corner.",
            "properties": {
                "x": {"type": "number"},
                "y": {"type": "number"},
                "width": {"type": "number"},
                "height": {"type": "number"}
            },
            "required": ["x", "y", "width", "height"]
        }),
    );
    properties.insert(
        "contrast".into(),
        json!({"type": "boolean", "description": "Estimate text contrast from a screenshot. Default true."}),
    );
    properties.insert(
        "largest_text".into(),
        json!({"type": "boolean", "description": "Also check the screen at the largest accessibility text size: switches the device's text size for a few seconds and restores it, even if the check fails. Default false."}),
    );
    properties.insert(
        "format".into(),
        json!({"type": "string", "enum": ["text", "json"], "description": "Output format: \"text\" (default) or \"json\" for structured issues and frames."}),
    );
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccessibilityCall {
    pub options: AuditOptions,
    pub json: bool,
}

pub fn parse(args: &Args) -> Result<AccessibilityCall, ToolFailure> {
    let element = match (args.non_empty("label")?, args.non_empty("identifier")?) {
        (Some(_), Some(_)) => {
            return Err(ToolFailure::Invalid(format!(
                "{NAME}: give label or identifier, not both."
            )));
        }
        (Some(label), None) => Some(ElementQuery::Label(label)),
        (None, Some(identifier)) => Some(ElementQuery::Identifier(identifier)),
        (None, None) => None,
    };
    let area = match args.value("area") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_area(value).ok_or_else(|| {
            args.invalid(
                "area",
                "an object with numbers x, y, width and height (width and height above 0)",
            )
        })?),
    };
    Ok(AccessibilityCall {
        options: AuditOptions {
            contrast: args.bool("contrast")?.unwrap_or(true),
            largest_text: args.bool("largest_text")?.unwrap_or(false),
            scope: Scope { area, element },
        },
        json: args.choice("format", &["text", "json"])? == Some("json"),
    })
}

fn parse_area(value: &Value) -> Option<Rect> {
    let number = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    };
    let rect = Rect::new(
        number("x")?,
        number("y")?,
        number("width")?,
        number("height")?,
    );
    (rect.width > 0.0 && rect.height > 0.0).then_some(rect)
}

pub fn summary(call: &AccessibilityCall) -> String {
    let scope = match &call.options.scope.element {
        Some(query) => format!(" of {}", query.short()),
        None if call.options.scope.area.is_some() => " of an area".to_owned(),
        None => String::new(),
    };
    let large = if call.options.largest_text {
        " at the largest text size"
    } else {
        ""
    };
    format!("Audit accessibility{scope}{large}")
}

/// Runs the audit. With `largest_text` it changes the text size, which is input to the device:
/// the caller holds the device's turn then (see `ToolSession::execute_on`). The first read of the
/// screen can take a while, so `before_switch` asks the device's holder again between it and the
/// switch (see `Executor::before_input`); if a person has taken the device meanwhile, the text
/// size is left alone and the call fails with the holder's sentence, with nothing it read. The
/// check at the largest size takes seconds, so `may_show` asks again before what it found is
/// returned (see `Executor::may_show_screen`); if a person has taken the device since, the audit
/// of the screen read before the switch (while the agents still held the device) is returned
/// without it, as an error. Without a check before a switch, a late refusal withholds the
/// whole audit. The text size is set back either way: the change was the agents'
/// own. A plain audit asks nothing here: a call that took a second or more is asked about as a
/// whole (`ToolSession::unless_read_late`).
pub async fn run(
    host: &ToolHost,
    device: &DeviceDescriptor,
    call: &AccessibilityCall,
    before_switch: impl AsyncFnOnce() -> Result<(), ToolFailure>,
    may_show: impl AsyncFnOnce() -> Result<Result<(), String>, ToolFailure>,
) -> Result<ToolOutput, ToolFailure> {
    let session = UprightSession::wrap(host.registry.session(&device.id).await?).await;
    let screen = session.display_info().map(|info| {
        let size = info.point_size();
        json!({
            "width": size.width,
            "height": size.height,
        })
    });
    let mut withheld = None;
    let mut base_confirmed = false;
    let mut refused = None;
    let report = accessibility::run_then(
        session,
        &call.options,
        async || match before_switch().await {
            Ok(()) => {
                base_confirmed = true;
                Ok(true)
            }
            Err(ToolFailure::Cancelled) => Err(DeviceError::Cancelled),
            Err(refusal) => {
                refused = Some(refusal);
                Ok(false)
            }
        },
        async || match may_show().await {
            Ok(Ok(())) => Ok(None),
            Ok(Err(sentence)) => {
                let note = format!(
                    "The check at the largest text size is not shown: {}",
                    super::session::no_longer_held(&sentence)
                );
                withheld = Some(sentence);
                Ok(Some(note))
            }
            Err(ToolFailure::Cancelled) => Err(DeviceError::Cancelled),
            Err(other) => Err(DeviceError::OperationFailed(other.to_string())),
        },
    )
    .await;
    if let Some(refusal) = refused {
        return Err(refusal);
    }
    // Only the check immediately before a size change confirmed the first screen.
    // If the size was already at its largest or could not change, no such check ran.
    if let Some(sentence) = &withheld
        && !base_confirmed
        && !matches!(report, Err(DeviceError::Cancelled))
    {
        return Ok(super::exec::withheld(
            call.json,
            None,
            super::exec::Withheld::Screen,
            sentence,
        ));
    }
    let report = report?;
    let withheld = withheld.is_some();
    let summary = if withheld {
        format!(
            "Largest text size not shown: {}",
            super::session::NO_LONGER_HELD
        )
    } else {
        format!(
            "Audit accessibility: {} errors, {} warnings, {} notices",
            report.count(accessibility::Severity::Error),
            report.count(accessibility::Severity::Warning),
            report.count(accessibility::Severity::Notice)
        )
    };
    let body = if call.json {
        let issues: Vec<Value> = report
            .issues
            .iter()
            .map(|issue| {
                let elements: Vec<Value> = issue
                    .elements
                    .iter()
                    .map(|el| {
                        json!({
                            "role": el.role,
                            "label": el.label,
                            "identifier": el.identifier,
                            "frame": {
                                "x": el.frame.x,
                                "y": el.frame.y,
                                "width": el.frame.width,
                                "height": el.frame.height,
                            },
                        })
                    })
                    .collect();
                json!({
                    "id": issue.id,
                    "check": issue.check.as_str(),
                    "severity": issue.severity.as_str(),
                    "title": issue.title,
                    "why": issue.why,
                    "fix": issue.fix,
                    "detail": issue.detail,
                    "estimated": issue.estimated,
                    "elements": elements,
                })
            })
            .collect();
        json!({
            "screen": screen,
            "elementsChecked": report.elements_checked,
            "contrastChecked": report.contrast_checked,
            "issues": issues,
            "notes": report.notes,
            "text": report.text(),
        })
        .to_string()
    } else {
        report.text()
    };
    let mut output = ToolOutput::text(body).with_summary(summary);
    output.is_error = withheld;
    Ok(output)
}
