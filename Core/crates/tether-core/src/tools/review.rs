//! The visual review MCP tools: `request_review`, `list_reviews`, `get_review`, `resolve_note`,
//! and `save_review`.

use serde_json::{Map, Value, json};

use super::args::Args;
use super::{Tool, ToolFailure, ToolHost, ToolOutput};
use crate::ax_refs::{self, RefOwner, ReviewSnapshot};
use crate::host::AgentClient;
use crate::model::{
    DeviceDescriptor, DeviceError, DeviceKind, ImageFormat, ImageResolution, Point, Rect,
    ScreenshotRequest, Size,
};
use crate::review::{
    AnnotationShape, DEFAULT_COLOR, ElementAnchor, NetworkAttachment, NoteKind, NoteStatus, Review,
    ReviewContextOptions, ReviewDraft, ReviewHostOutcome, ReviewNoteDraft, ReviewOutcome,
    ReviewScreenDraft, build_review_tool_output, build_review_tool_output_with, format_list_json,
    format_list_text,
};
use crate::upright::UprightSession;

/// Maximum number of notes allowed in one `save_review` call.
pub const MAX_NOTES_PER_REVIEW: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct NoteStatusUpdate {
    pub note: u32,
    pub status: NoteStatus,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReviewCall {
    Request {
        message: String,
        json: bool,
    },
    List {
        open_only: bool,
        limit: usize,
        json: bool,
    },
    Get {
        id: String,
        include_images: bool,
        raw_screens: bool,
        screens_only: bool,
        json: bool,
    },
    ResolveNote {
        review_id: String,
        note: u32,
        summary: String,
        needs_user: bool,
        capture_after: bool,
        // The record selected before claiming the device, including its edit revision.
        prepared: Option<Box<Review>>,
    },
    Save {
        device_registration: Option<String>,
        review_id: Option<String>,
        edit_token: Option<String>,
        delete: bool,
        note_status: Option<NoteStatusUpdate>,
        request_id: Option<String>,
        outcome: ReviewOutcome,
        prompt: Option<String>,
        title: Option<String>,
        notes: Vec<ReviewNoteDraft>,
        context: Option<ReviewContextOptions>,
        json: bool,
    },
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::RequestReview => "request_review",
        Tool::ListReviews => "list_reviews",
        Tool::GetReview => "get_review",
        Tool::ResolveNote => "resolve_note",
        Tool::SaveReview => "save_review",
        _ => unreachable!("not a review tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::RequestReview => "Request visual review",
        Tool::ListReviews => "List reviews",
        Tool::GetReview => "Read review",
        Tool::ResolveNote => "Resolve review note",
        Tool::SaveReview => "Save visual review",
        _ => unreachable!("not a review tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::RequestReview => {
            "Ask the person at Tether to review the device's current screen and draw annotated notes on it, waiting until they approve, send notes, or decline. Returns numbered notes with accessibility element refs (@e…), coordinates, marked screenshots, and zoomed per-note crops."
        }
        Tool::ListReviews => {
            "List saved visual reviews and any pending review requests, newest first, with counts of open, resolved, and accepted notes."
        }
        Tool::GetReview => {
            "Read a saved visual review by id (such as \"r1\" or \"latest\"), returning its numbered notes, accessibility refs, coordinates, marked screenshots, and zoomed per-note crops."
        }
        Tool::ResolveNote => {
            "Mark a visual review note resolved or needing the user's help. A fresh crop checks the original device's holder. To save a summary offline, set capture_after to false. A local device filter must then match the saved device ID exactly."
        }
        Tool::SaveReview => {
            "Save a visual review with annotated notes on the device's current screen (freezing a PNG screenshot and accessibility snapshot) or answer a pending request_review by request_id."
        }
        _ => unreachable!("not a review tool"),
    }
}

pub fn schema(tool: Tool) -> Map<String, Value> {
    let device = json!({
        "type": "string",
        "description": "Device id or name from list_devices. Optional when one device is booted."
    });
    let format = json!({
        "type": "string",
        "description": "text (default) for reading, or json for structured data with file paths.",
        "enum": ["text", "json"]
    });
    let mut properties = Map::new();
    let required: &[&str] = match tool {
        Tool::RequestReview => {
            properties.insert("device".into(), device);
            properties.insert(
                "message".into(),
                json!({
                    "type": "string",
                    "description": "What you changed or want the person to check on screen, e.g. \"Moved Total under the dates. Please check the booking screen.\""
                }),
            );
            properties.insert("format".into(), format);
            &["message"]
        }
        Tool::ListReviews => {
            properties.insert("device".into(), device);
            properties.insert(
                "open_only".into(),
                json!({
                    "type": "boolean",
                    "description": "Only include reviews that still have open or needs-user notes. Default false."
                }),
            );
            properties.insert(
                "limit".into(),
                json!({
                    "type": "integer",
                    "description": "Maximum reviews to return, 1 to 100. Default 20.",
                    "minimum": 1,
                    "maximum": 100
                }),
            );
            properties.insert("format".into(), format);
            &[]
        }
        Tool::GetReview => {
            properties.insert(
                "id".into(),
                json!({
                    "type": "string",
                    "description": "Review id such as \"r1\", or \"latest\" for the newest review."
                }),
            );
            properties.insert("device".into(), device);
            properties.insert(
                "include_images".into(),
                json!({
                    "type": "boolean",
                    "description": "Attach marked screenshots and per-note crops inline. Default true."
                }),
            );
            properties.insert(
                "raw_screens".into(),
                json!({
                    "type": "boolean",
                    "description": "When include_images is true, attach shared screenshots as unmarked raw PNGs for editing. Default false."
                }),
            );
            properties.insert(
                "screens_only".into(),
                json!({
                    "type": "boolean",
                    "description": "When include_images is true, attach only shared screen previews without per-note crops. Default false."
                }),
            );
            properties.insert("format".into(), format);
            &["id"]
        }
        Tool::ResolveNote => {
            properties.insert(
                "review_id".into(),
                json!({
                    "type": "string",
                    "description": "Review id containing the note, e.g. \"r1\"."
                }),
            );
            properties.insert(
                "note".into(),
                json!({
                    "type": "integer",
                    "description": "1-based note number from the review, e.g. 1.",
                    "minimum": 1
                }),
            );
            properties.insert(
                "summary".into(),
                json!({
                    "type": "string",
                    "description": "Short summary of the fix or answer, or why the person is needed."
                }),
            );
            properties.insert(
                "needs_user".into(),
                json!({
                    "type": "boolean",
                    "description": "Set true when the note cannot be completed without the person (sign-in, Face ID, payment). Default false."
                }),
            );
            properties.insert(
                "capture_after".into(),
                json!({
                    "type": "boolean",
                    "description": "Capture the marked region again on the original device. Skipped for needs_user or when crops are excluded. Set false to update only the note."
                }),
            );
            properties.insert("device".into(), device);
            &["review_id", "note", "summary"]
        }
        Tool::SaveReview => {
            let point = json!({
                "type": "object",
                "properties": {"x": {"type": "number"}, "y": {"type": "number"}}
            });
            let frame = json!({
                "type": "object",
                "properties": {
                    "x": {"type": "number"}, "y": {"type": "number"},
                    "width": {"type": "number"}, "height": {"type": "number"}
                }
            });
            properties.insert("device".into(), device);
            properties.insert(
                "review_id".into(),
                json!({
                    "type": "string",
                    "description": "Existing review id (e.g. \"r1\") to update in-place, delete, or accept/reopen a note on."
                }),
            );
            properties.insert(
                "device_registration".into(),
                json!({
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 128,
                    "description": "Supplied automatically by Web Remote for the selected guest. Omit on local calls. It grants no access."
                }),
            );
            properties.insert(
                "edit_token".into(),
                json!({
                    "type": "string",
                    "minLength": 1,
                    "description": "Pass the editToken from get_review or list_reviews with review_id to reject stale changes. Required in paired browsers."
                }),
            );
            properties.insert(
                "remove".into(),
                json!({
                    "type": "boolean",
                    "description": "When true with review_id, removes that saved review."
                }),
            );
            properties.insert(
                "note_status".into(),
                json!({
                    "type": "object",
                    "description": "When set with review_id, updates one note's status (accept or reopen).",
                    "properties": {
                        "note": {"type": "integer", "minimum": 1},
                        "status": {"type": "string", "enum": ["open", "accepted"]},
                        "comment": {"type": "string"}
                    }
                }),
            );
            properties.insert(
                "request_id".into(),
                json!({
                    "type": "string",
                    "description": "Pending request_review id to answer, if replying to a waiting agent."
                }),
            );
            properties.insert(
                "outcome".into(),
                json!({
                    "type": "string",
                    "description": "\"submitted\" (default when notes are given), \"approved\" (no notes), or \"declined\".",
                    "enum": ["submitted", "approved", "declined"]
                }),
            );
            properties.insert(
                "prompt".into(),
                json!({
                    "type": "string",
                    "description": "Optional prompt or context message for the review."
                }),
            );
            properties.insert(
                "title".into(),
                json!({
                    "type": "string",
                    "description": "Optional title for the captured screen."
                }),
            );
            properties.insert(
                "notes".into(),
                json!({
                    "type": "array",
                    "description": "Annotated notes on the current screen (up to 50).",
                    "maxItems": MAX_NOTES_PER_REVIEW,
                    "items": {
                        "type": "object",
                        "properties": {
                            "number": {"type": "integer", "minimum": 1},
                            "kind": {"type": "string", "enum": ["bug", "change", "question"]},
                            "text": {"type": "string"},
                            "shapes": {
                                "type": "array",
                                "description": "Drawings on the screen, in points: a rect has frame, an arrow from and to, a freehand line points, a text at and text.",
                                "items": {"type": "object", "properties": {
                                    "kind": {"type": "string", "enum": ["rect", "arrow", "freehand", "text"]},
                                    "color": {"type": "string"},
                                    "frame": frame,
                                    "from": point,
                                    "to": point,
                                    "points": {"type": "array", "items": point},
                                    "at": point,
                                    "text": {"type": "string"}
                                }}
                            },
                            "elements": {
                                "type": "array",
                                "description": "Elements the note is about, as describe_ui gives them; each needs its frame.",
                                "items": {"type": "object", "properties": {
                                    "ref": {"type": "string"},
                                    "role": {"type": "string"},
                                    "label": {"type": "string"},
                                    "value": {"type": "string"},
                                    "identifier": {"type": "string"},
                                    "enabled": {"type": "boolean"},
                                    "frame": frame
                                }}
                            },
                            "linked_notes": {"type": "array", "items": {"type": "integer", "minimum": 1}},
                            "network": {
                                "type": "array",
                                "description": "Captured requests the note is about.",
                                "items": {"type": "object", "properties": {
                                    "request_id": {"type": "string"},
                                    "method": {"type": "string"},
                                    "url": {"type": "string"},
                                    "status": {"type": "integer"},
                                    "summary": {"type": "string"}
                                }}
                            }
                        }
                    }
                }),
            );
            properties.insert(
                "context".into(),
                json!({
                    "type": "object",
                    "description": "Choose what to share (includeScreenshot, includeCrops, includeElements, includeNetwork, includeLogs). Edits can narrow this choice. These choices limit what Tether sends: the original images stay in local history on disk, readable by local processes."
                }),
            );
            properties.insert("format".into(), format);
            &[]
        }
        _ => unreachable!("not a review tool"),
    };

    let mut out = Map::new();
    out.insert("type".into(), "object".into());
    out.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        out.insert("required".into(), json!(required));
    }
    out
}

impl ReviewCall {
    pub fn parse(tool: Tool, args: &Args) -> Result<Self, ToolFailure> {
        let json_format = |args: &Args| -> Result<bool, ToolFailure> {
            Ok(args.choice("format", &["text", "json"])? == Some("json"))
        };
        match tool {
            Tool::RequestReview => Ok(Self::Request {
                message: args.required_string("message")?,
                json: json_format(args)?,
            }),
            Tool::ListReviews => Ok(Self::List {
                open_only: args.bool("open_only")?.unwrap_or(false),
                limit: args
                    .int("limit", 1, 100)?
                    .unwrap_or(super::defaults::REVIEW_LIMIT) as usize,
                json: json_format(args)?,
            }),
            Tool::GetReview => Ok(Self::Get {
                id: args.required_string("id")?,
                include_images: args.bool("include_images")?.unwrap_or(true),
                raw_screens: args.bool("raw_screens")?.unwrap_or(false),
                screens_only: args.bool("screens_only")?.unwrap_or(false),
                json: json_format(args)?,
            }),
            Tool::ResolveNote => {
                let review_id = args.required_string("review_id")?;
                let note = args
                    .int("note", 1, 10_000)?
                    .ok_or_else(|| args.required_error("note"))? as u32;
                let summary = args.required_string("summary")?;
                let needs_user = args.bool("needs_user")?.unwrap_or(false);
                let capture_after = args.bool("capture_after")?.unwrap_or(true) && !needs_user;
                Ok(Self::ResolveNote {
                    review_id,
                    note,
                    summary,
                    needs_user,
                    capture_after,
                    prepared: None,
                })
            }
            Tool::SaveReview => {
                let review_id = args.non_empty("review_id")?;
                let device_registration = args.string("device_registration")?;
                if device_registration
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty() || value.len() > 128)
                {
                    return Err(
                        args.invalid("device_registration", "a browser device registration")
                    );
                }
                let edit_token = args.string("edit_token")?;
                if let Some(token) = &edit_token
                    && (token.trim().is_empty() || review_id.is_none())
                {
                    return Err(args.invalid("edit_token", "a nonempty version with review_id"));
                }
                let delete = args.bool("remove")?.unwrap_or(false);
                let note_status = parse_note_status_update(args)?;
                let request_id = args.non_empty("request_id")?;
                let prompt = args.non_empty("prompt")?;
                let title = args.non_empty("title")?;
                let notes = parse_notes(args)?;
                let outcome =
                    match args.choice("outcome", &["submitted", "approved", "declined"])? {
                        Some("approved") => ReviewOutcome::Approved,
                        Some("declined") => ReviewOutcome::Declined,
                        Some("submitted") => ReviewOutcome::Submitted,
                        _ => {
                            if notes.is_empty() && request_id.is_some() {
                                ReviewOutcome::Approved
                            } else {
                                ReviewOutcome::Submitted
                            }
                        }
                    };
                let context = parse_context(args)?;
                Ok(Self::Save {
                    device_registration,
                    review_id,
                    edit_token,
                    delete,
                    note_status,
                    request_id,
                    outcome,
                    prompt,
                    title,
                    notes,
                    context,
                    json: json_format(args)?,
                })
            }
            _ => unreachable!("not a review tool"),
        }
    }

    /// Resolve an explicit device (including aliases) before picking "latest". Bind the
    /// version we selected across the claim, which can wait for another person to finish.
    pub(super) async fn prepare_resolution(
        &mut self,
        host: &ToolHost,
        query: Option<&str>,
        owner: &RefOwner,
    ) -> Result<Option<DeviceDescriptor>, ToolFailure> {
        let Self::ResolveNote {
            review_id,
            note,
            capture_after,
            prepared,
            ..
        } = self
        else {
            return Ok(None);
        };
        let selected = match query {
            Some(id) => match host.registry.resolve(Some(id)).await {
                // An offline device's exact ID still identifies its local history,
                // even if a different connected device now has that display name.
                Ok(device)
                    if *owner == RefOwner::Agents
                        && device.id != id
                        && host.reviews.get("latest", Some(id)).is_some() =>
                {
                    None
                }
                Ok(device) => Some(device),
                // Ambiguous display names cannot hide an exact local history ID.
                // Duplicate device IDs produce a separate conflict and still fail.
                Err(DeviceError::AmbiguousDevice { .. })
                    if *owner == RefOwner::Agents
                        && host.reviews.get("latest", Some(id)).is_some() =>
                {
                    None
                }
                // Local notes can outlive the device. Keep the original filter
                // and let the stored review determine whether a live read is needed.
                Err(DeviceError::DeviceNotFound(_)) if *owner == RefOwner::Agents => None,
                Err(error) => return Err(error.into()),
            },
            None => None,
        };
        let existing = host
            .reviews
            .get(
                review_id,
                selected.as_ref().map(|d| d.id.as_str()).or(query),
            )
            .ok_or_else(|| ToolFailure::Failed(format!("Review \"{review_id}\" was not found.")))?;
        let target = existing
            .notes
            .iter()
            .find(|n| n.number == *note)
            .ok_or_else(|| {
                ToolFailure::Failed(format!("Review {review_id} has no note #{note}."))
            })?;
        *capture_after &= existing.context.include_crops
            && (target.crop_rect.is_some() || target.bounding_box().is_some());
        let device = if *capture_after {
            let original = match selected {
                Some(d) => d,
                None if query.is_some() => return Err(missing_review_device()),
                None => host
                    .registry
                    .resolve(Some(&existing.device_id))
                    .await
                    .map_err(|err| match err {
                        DeviceError::DeviceNotFound(_) => missing_review_device(),
                        other => other.into(),
                    })?,
            };
            // A matching name cannot replace a missing ID. Older emulator reviews without
            // an AVD generation cannot prove that the same name still means the same AVD.
            if original.id != existing.device_id
                || original.kind.as_str() != existing.device_kind
                || (original.kind == DeviceKind::Emulator && existing.device_generation.is_none())
            {
                return Err(missing_review_device());
            }
            Some(original)
        } else {
            // Local summary-only resolutions can work entirely offline.
            selected
        };
        review_id.clone_from(&existing.id);
        *prepared = Some(Box::new(existing));
        Ok(device)
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Request { message, .. } => format!("Request review: {}", shorten(message, 60)),
            Self::List {
                open_only: true, ..
            } => "List open reviews".into(),
            Self::List { .. } => "List reviews".into(),
            Self::Get { id, .. } => format!("Read review {id}"),
            Self::ResolveNote {
                review_id,
                note,
                needs_user,
                ..
            } => {
                if *needs_user {
                    format!("Mark review {review_id} note #{note} as needs user")
                } else {
                    format!("Resolve review {review_id} note #{note}")
                }
            }
            Self::Save {
                review_id,
                delete,
                note_status,
                notes,
                outcome,
                ..
            } => {
                if let Some(id) = review_id {
                    if *delete {
                        format!("Delete review {id}")
                    } else if let Some(upd) = note_status {
                        format!("Update review {id} note #{}", upd.note)
                    } else {
                        format!("Update review {id} ({} notes)", notes.len())
                    }
                } else if *outcome == ReviewOutcome::Approved {
                    "Approve visual review".into()
                } else if *outcome == ReviewOutcome::Declined {
                    "Decline visual review".into()
                } else {
                    format!("Save review ({} notes)", notes.len())
                }
            }
        }
    }
}

fn shorten(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn parse_note_status_update(args: &Args) -> Result<Option<NoteStatusUpdate>, ToolFailure> {
    let Some(val) = args.value("note_status") else {
        return Ok(None);
    };
    let Value::Object(map) = val else {
        return Err(args.invalid("note_status", "a JSON object"));
    };
    let note = map
        .get("note")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n >= 1)
        .ok_or_else(|| args.invalid("note_status.note", "a positive note number"))?;
    let status = match map.get("status").and_then(Value::as_str) {
        Some("accepted") => NoteStatus::Accepted,
        Some("open") => NoteStatus::Open,
        _ => {
            return Err(args.invalid("note_status.status", "\"open\" or \"accepted\""));
        }
    };
    let comment = map
        .get("comment")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Ok(Some(NoteStatusUpdate {
        note,
        status,
        comment,
    }))
}

fn parse_context(args: &Args) -> Result<Option<ReviewContextOptions>, ToolFailure> {
    let Some(val) = args.value("context") else {
        return Ok(None);
    };
    let Value::Object(map) = val else {
        return Err(args.invalid("context", "a JSON object"));
    };
    let bool_field = |camel: &str, snake: &str, default: bool| {
        map.get(camel)
            .or_else(|| map.get(snake))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    Ok(Some(ReviewContextOptions {
        include_screenshot: bool_field("includeScreenshot", "include_screenshot", true),
        include_crops: bool_field("includeCrops", "include_crops", true),
        include_elements: bool_field("includeElements", "include_elements", true),
        include_network: bool_field("includeNetwork", "include_network", false),
        include_logs: bool_field("includeLogs", "include_logs", false),
    }))
}

fn parse_notes(args: &Args) -> Result<Vec<ReviewNoteDraft>, ToolFailure> {
    let Some(items) = args.object_array("notes")? else {
        return Ok(Vec::new());
    };
    if items.len() > MAX_NOTES_PER_REVIEW {
        return Err(args.invalid("notes", &format!("at most {MAX_NOTES_PER_REVIEW} notes")));
    }
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let obj = item.as_object().expect("checked by object_array");
        let number = obj
            .get("number")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n >= 1)
            .unwrap_or((idx + 1) as u32);
        let screen_index = obj
            .get("screenIndex")
            .or_else(|| obj.get("screen_index"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n >= 1)
            .unwrap_or(1);
        let kind = obj
            .get("kind")
            .and_then(Value::as_str)
            .and_then(NoteKind::parse)
            .unwrap_or(NoteKind::Change);
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_owned();
        let shapes = parse_shapes(obj.get("shapes"))?;
        let elements = parse_elements(obj.get("elements"))?;
        let linked_notes = obj
            .get("linkedNotes")
            .or_else(|| obj.get("linked_notes"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().and_then(|n| u32::try_from(n).ok()))
                    .filter(|&n| n >= 1)
                    .collect()
            })
            .unwrap_or_default();
        let network = parse_network(obj.get("network"));
        out.push(ReviewNoteDraft {
            number,
            screen_index,
            kind,
            text,
            shapes,
            elements,
            linked_notes,
            network,
        });
    }
    Ok(out)
}

fn parse_shapes(value: Option<&Value>) -> Result<Vec<AnnotationShape>, ToolFailure> {
    let Some(Value::Array(items)) = value else {
        return Ok(Vec::new());
    };
    let mut shapes = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let color = obj
            .get("color")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_COLOR)
            .to_owned();
        match obj.get("kind").and_then(Value::as_str).unwrap_or("rect") {
            "rect" => {
                if let Some(frame) = obj.get("frame").and_then(parse_rect) {
                    shapes.push(AnnotationShape::Rect { frame, color });
                }
            }
            "arrow" => {
                if let (Some(from), Some(to)) = (
                    obj.get("from").and_then(parse_point),
                    obj.get("to").and_then(parse_point),
                ) {
                    shapes.push(AnnotationShape::Arrow { from, to, color });
                }
            }
            "freehand" => {
                let points: Vec<Point> = obj
                    .get("points")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(parse_point).collect())
                    .unwrap_or_default();
                if !points.is_empty() {
                    shapes.push(AnnotationShape::Freehand { points, color });
                }
            }
            "text" => {
                if let Some(at) = obj.get("at").and_then(parse_point) {
                    let text = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    shapes.push(AnnotationShape::Text { at, text, color });
                }
            }
            other => {
                return Err(ToolFailure::Invalid(format!(
                    "save_review: unknown shape kind \"{other}\"."
                )));
            }
        }
    }
    Ok(shapes)
}

fn parse_elements(value: Option<&Value>) -> Result<Vec<ElementAnchor>, ToolFailure> {
    let Some(Value::Array(items)) = value else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(frame) = obj.get("frame").and_then(parse_rect) else {
            continue;
        };
        let reference = obj
            .get("reference")
            .or_else(|| obj.get("ref"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let role = obj
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("Element")
            .to_owned();
        let label = obj
            .get("label")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let value = obj
            .get("value")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let identifier = obj
            .get("identifier")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        out.push(ElementAnchor {
            reference,
            role,
            label,
            value,
            identifier,
            enabled,
            frame,
        });
    }
    Ok(out)
}

fn parse_network(value: Option<&Value>) -> Vec<NetworkAttachment> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            Some(NetworkAttachment {
                request_id: obj
                    .get("requestId")
                    .or_else(|| obj.get("request_id"))
                    .or_else(|| obj.get("id"))
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| v.as_u64().map(|n| n.to_string()))
                    })
                    .unwrap_or_default(),
                method: obj
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("GET")
                    .to_owned(),
                url: obj
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                status: obj
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok()),
                summary: obj
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

fn parse_point(v: &Value) -> Option<Point> {
    let obj = v.as_object()?;
    let x = obj.get("x")?.as_f64()?;
    let y = obj.get("y")?.as_f64()?;
    (x.is_finite() && y.is_finite()).then_some(Point::new(x, y))
}

fn parse_rect(v: &Value) -> Option<Rect> {
    let obj = v.as_object()?;
    let x = obj.get("x")?.as_f64()?;
    let y = obj.get("y")?.as_f64()?;
    let width = obj.get("width")?.as_f64()?;
    let height = obj.get("height")?.as_f64()?;
    (x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite())
        .then_some(Rect::new(x, y, width, height))
}

fn missing_review_device() -> ToolFailure {
    ToolFailure::Failed(
        "The review's device is gone or cannot be identified, so no after-crop can be captured. \
         Resolve the note without one (--no-after, or capture_after: false)."
            .into(),
    )
}

async fn after_screen(host: &ToolHost, existing: &Review) -> Result<Vec<u8>, ToolFailure> {
    let id = &existing.device_id;
    let session = if existing.device_kind == DeviceKind::Emulator.as_str() {
        let generation = existing
            .device_generation
            .as_deref()
            .filter(|value| !value.is_empty())
            .ok_or_else(missing_review_device)?;
        host.registry.emulator_session(id, generation).await
    } else {
        host.registry.session(id).await
    }
    .map_err(|error| match error {
        DeviceError::DeviceNotFound(_) => missing_review_device(),
        _ => unavailable_screen(),
    })?;
    let actual = session.device();
    if actual.id != existing.device_id
        || actual.kind.as_str() != existing.device_kind
        || (actual.kind == DeviceKind::Emulator
            && session.emulator_generation() != existing.device_generation)
    {
        return Err(missing_review_device());
    }
    // Even measuring a turned screen can read the UI. Check the opened device first.
    let session = UprightSession::wrap(session).await;
    session
        .screenshot(ScreenshotRequest::new(
            ImageFormat::Png,
            ImageResolution::Native,
        ))
        .await
        .map(|shot| shot.data)
        .map_err(|_| unavailable_screen())
}

fn unavailable_screen() -> ToolFailure {
    ToolFailure::Failed(
        "Could not read the original screen. The note is still open. Retry, or save only the summary \
         (--no-after, or capture_after: false).".into(),
    )
}

/// Runs `list_reviews`, `get_review`, `resolve_note`, and `save_review`.
pub(super) async fn run(
    host: &ToolHost,
    client: &AgentClient,
    refs: &RefOwner,
    device: Option<&DeviceDescriptor>,
    call: &ReviewCall,
    holder: &dyn super::exec::HolderCheck,
) -> Result<ToolOutput, ToolFailure> {
    let device_id = device.map(|d| d.id.as_str());
    match call {
        ReviewCall::Request { .. } => Err(ToolFailure::Failed(
            "request_review runs in the session.".into(),
        )),
        ReviewCall::List {
            open_only,
            limit,
            json,
        } => {
            let reviews = host
                .reviews
                .list_with(device_id, *open_only, *limit, |review| {
                    let mut summary = review.summary();
                    if !review.context.include_screenshot {
                        summary.first_screen_file = None;
                    }
                    summary
                });
            let pending = host.reviews.pending(device_id);
            let text = if *json {
                format_list_json(&reviews, &pending).to_string()
            } else {
                format_list_text(&reviews, &pending)
            };
            Ok(ToolOutput::text(text))
        }
        ReviewCall::Get {
            id,
            include_images,
            raw_screens,
            screens_only,
            json,
        } => host
            .reviews
            .read_with(id, device_id, |review| {
                let folder = host.reviews.review_dir(&review.id);
                build_review_tool_output_with(
                    &review,
                    &folder,
                    *json,
                    *include_images,
                    *raw_screens,
                    *screens_only,
                )
            })
            .ok_or_else(|| {
                if id.eq_ignore_ascii_case("latest") {
                    ToolFailure::Failed("No saved reviews found.".into())
                } else {
                    ToolFailure::Failed(format!("Review \"{id}\" was not found."))
                }
            }),
        ReviewCall::ResolveNote {
            review_id,
            note,
            summary,
            needs_user,
            capture_after,
            prepared,
        } => {
            let began = tokio::time::Instant::now();
            let existing = prepared.as_deref().ok_or_else(|| {
                ToolFailure::Failed("Select the saved review before resolving a note.".into())
            })?;
            let after_png = if *capture_after {
                let target = &existing.device_id;
                if device_id != Some(target.as_str()) {
                    return Err(missing_review_device());
                }
                if host.reviews.get(review_id, device_id).as_ref() != Some(existing) {
                    return Err(ToolFailure::Failed(format!(
                        "Review {review_id} changed. Read it again before resolving the note."
                    )));
                }
                let shot = after_screen(host, existing).await;
                // Recheck even if opening the session or taking the screenshot failed. A
                // late failure should leave the note open, just like a withheld screen.
                if began.elapsed() >= super::exec::ASK_BEFORE_A_LATE_SCREEN
                    && let Err(sentence) = holder.ask_again(target).await?
                {
                    return Ok(super::exec::withheld(
                        false,
                        None,
                        super::exec::Withheld::Screen,
                        &sentence,
                    ));
                }
                Some(shot?)
            } else {
                None
            };
            let (updated, resolved) = host
                .reviews
                .resolve_current(
                    existing,
                    *note,
                    summary.clone(),
                    *needs_user,
                    Some(client.name.clone()),
                    after_png.as_deref(),
                )
                .map_err(ToolFailure::Failed)?;
            let remaining = updated.open_note_count();
            let state_text = if *needs_user {
                "marked as needing the user"
            } else {
                "resolved"
            };
            let crop_text = resolved
                .resolution
                .as_ref()
                .and_then(|r| r.after_crop_file.as_deref())
                .map(|f| format!(" After-crop saved to {f}."))
                .unwrap_or_default();
            let left = if remaining == 0 {
                "All notes in this review are now addressed.".to_owned()
            } else if remaining == 1 {
                "1 open note remains.".to_owned()
            } else {
                format!("{remaining} open notes remain.")
            };
            Ok(ToolOutput::text(format!(
                "Review {review_id} note #{note} {state_text}.{crop_text} {left}"
            )))
        }
        ReviewCall::Save {
            device_registration,
            review_id,
            edit_token,
            delete,
            note_status,
            request_id,
            outcome,
            prompt,
            title,
            notes,
            context,
            json,
        } => {
            let registration = if matches!(refs, RefOwner::Person) {
                let Some((id, value)) = device_id.zip(device_registration.as_deref()) else {
                    return Err(ToolFailure::Failed(DEVICE_CHANGED.into()));
                };
                let current = host
                    .registry
                    .review_check(id, value)
                    .await
                    .ok_or_else(|| ToolFailure::Failed(DEVICE_CHANGED.into()))?;
                Some(BrowserTarget { value, current })
            } else {
                None
            };
            let check = || verify_registration(&registration);
            check().map_err(ToolFailure::Failed)?;
            if let Some(id) = review_id {
                if *delete {
                    host.reviews
                        .delete_on(id, device_id, edit_token.as_deref())
                        .map_err(ToolFailure::Failed)?;
                    return Ok(ToolOutput::text(format!("Deleted review {id}.")));
                }
                if let Some(upd) = note_status {
                    let updated = host
                        .reviews
                        .set_note_status_on(
                            id,
                            device_id,
                            edit_token.as_deref(),
                            upd.note,
                            upd.status,
                            upd.comment.clone(),
                        )
                        .map_err(ToolFailure::Failed)?;
                    let folder = host.reviews.review_dir(&updated.id);
                    return Ok(build_review_tool_output(&updated, &folder, *json, false));
                }
                let saved = host
                    .reviews
                    .edit_review(id, device_id, edit_token.as_deref(), |existing| {
                        check()?;
                        let context = edit_context(existing, *context, notes)?;
                        let screens = existing
                            .screens
                            .iter()
                            .map(|s| ReviewScreenDraft {
                                title: s.title.clone(),
                                bundle_id: s.bundle_id.clone(),
                                size: s.size,
                                scale: s.scale,
                                // Empty bytes reuse the raw image named by the saved review.
                                png_bytes: Vec::new(),
                                elements: s.elements.clone(),
                            })
                            .collect();
                        Ok(with_screen_refs(ReviewDraft {
                            device_id: existing.device_id.clone(),
                            device_name: existing.device_name.clone(),
                            device_kind: existing.device_kind.clone(),
                            device_generation: existing.device_generation.clone(),
                            expected_revision: existing.revision.clone(),
                            requested_by: existing.requested_by.clone(),
                            prompt: prompt.clone().or_else(|| existing.prompt.clone()),
                            outcome: *outcome,
                            context,
                            screens,
                            notes: notes.clone(),
                            network_summary: existing.network_summary.clone(),
                            logs_summary: existing.logs_summary.clone(),
                        }))
                    })
                    .map_err(ToolFailure::Failed)?;
                let folder = host.reviews.review_dir(&saved.id);
                return Ok(build_review_tool_output(&saved, &folder, *json, false));
            }

            if let Some(req_id) = request_id {
                let answer = match outcome {
                    ReviewOutcome::Declined => {
                        Some((ReviewHostOutcome::Declined, "Declined the review request."))
                    }
                    ReviewOutcome::Approved if notes.is_empty() => Some((
                        ReviewHostOutcome::Approved,
                        "Approved the screen with no notes.",
                    )),
                    _ => None,
                };
                if let Some((outcome, text)) = answer {
                    host.reviews
                        .answer_pending_on(req_id, device_id, || {
                            check()?;
                            Ok((outcome, ()))
                        })
                        .map_err(ToolFailure::Failed)?;
                    return Ok(ToolOutput::text(text));
                }
                if !host
                    .reviews
                    .pending(device_id)
                    .iter()
                    .any(|req| req.id == *req_id)
                {
                    return Err(ToolFailure::Failed(
                        "No matching pending review request.".into(),
                    ));
                }
            }

            let context = context.unwrap_or_default();
            let device = device.ok_or_else(|| {
                ToolFailure::Failed("No device is booted to capture a review from.".into())
            })?;
            let include_elements = context.include_elements && *outcome != ReviewOutcome::Declined;
            let began = tokio::time::Instant::now();
            let (mut screen, snapshot, device_generation) = capture_screen_context(
                host,
                device,
                recipient(refs),
                include_elements,
                &registration,
            )
            .await?;
            // A frozen review is still private. Check before saving it, publishing its refs
            // or answering the pending request.
            if began.elapsed() >= super::exec::ASK_BEFORE_A_LATE_SCREEN
                && let Err(sentence) = holder.ask_again(&device.id).await?
            {
                return Ok(super::exec::withheld(
                    *json,
                    None,
                    super::exec::Withheld::Screen,
                    &sentence,
                ));
            }
            if title.is_some() {
                screen.title.clone_from(title);
            }

            let draft = ReviewDraft {
                device_id: device.id.clone(),
                device_name: device.name.clone(),
                device_kind: device.kind.as_str().to_owned(),
                device_generation,
                expected_revision: None,
                requested_by: None,
                prompt: prompt.clone(),
                outcome: *outcome,
                context,
                screens: vec![screen],
                notes: notes.clone(),
                network_summary: None,
                logs_summary: None,
            };
            let save = || {
                check()?;
                let saved = host.reviews.save_review(with_screen_refs(draft))?;
                if let Some(snapshot) = snapshot
                    && check().is_ok()
                {
                    snapshot.publish();
                }
                Ok(saved)
            };
            let saved = if let Some(req_id) = request_id {
                host.reviews.answer_pending_on(req_id, device_id, || {
                    let saved = save()?;
                    let outcome = ReviewHostOutcome::Submitted {
                        review_id: saved.id.clone(),
                    };
                    Ok((outcome, saved))
                })
            } else {
                save()
            }
            .map_err(ToolFailure::Failed)?;

            let folder = host.reviews.review_dir(&saved.id);
            Ok(build_review_tool_output(&saved, &folder, *json, false))
        }
    }
}

/// Tool edits can narrow the saved selection. Only the local editor can share
/// additional context from its original files.
fn edit_context(
    existing: &Review,
    requested: Option<ReviewContextOptions>,
    notes: &[ReviewNoteDraft],
) -> Result<ReviewContextOptions, String> {
    let mut context = requested.unwrap_or(existing.context);
    context.include_screenshot &= existing.context.include_screenshot;
    context.include_crops &= existing.context.include_crops;
    context.include_elements &= existing.context.include_elements;
    context.include_network &= existing.context.include_network;
    context.include_logs &= existing.context.include_logs;

    // If only crops were shared, moving a mark could reveal a new part of the
    // original screen. Allow text edits without changing the shared region.
    if !existing.context.include_screenshot && context.include_crops {
        for note in notes {
            if note.shapes.is_empty() && note.elements.is_empty() {
                continue;
            }
            if !existing.notes.iter().any(|saved| {
                saved.number == note.number
                    && saved.screen_index == note.screen_index
                    && saved.shapes == note.shapes
                    && (!context.include_elements
                        || saved
                            .elements
                            .iter()
                            .map(|e| e.frame)
                            .eq(note.elements.iter().map(|e| e.frame)))
            }) {
                return Err(
                    "To change crop regions on a private screenshot, edit the review on the Mac."
                        .into(),
                );
            }
        }
    }
    Ok(context)
}

/// The person sends the review to the local agents. An agent's own review stays its own.
pub(super) fn recipient(refs: &RefOwner) -> &RefOwner {
    match refs {
        RefOwner::Person => &RefOwner::Agents,
        owner => owner,
    }
}

/// Notes may carry older refs or the browser's private refs. Rebind each one to the
/// submitted screen, dropping the ref if the control moved or is ambiguous.
fn with_screen_refs(mut draft: ReviewDraft) -> ReviewDraft {
    if draft.context.include_elements {
        for note in &mut draft.notes {
            let screen = draft
                .screens
                .get(note.screen_index.saturating_sub(1) as usize);
            for anchor in &mut note.elements {
                let mut matches = screen
                    .into_iter()
                    .flat_map(|s| &s.elements)
                    .filter(|e| e.same_element(anchor));
                anchor.reference = match (matches.next(), matches.next()) {
                    (Some(one), None) => one.reference.clone(),
                    _ => None,
                };
            }
        }
    }
    draft
}

pub(super) fn anchors(snapshot: ax_refs::Snapshot) -> Vec<ElementAnchor> {
    snapshot
        .elements
        .into_iter()
        .map(|e| ElementAnchor {
            reference: Some(e.reference),
            role: e.role,
            label: e.label,
            value: e.value,
            identifier: e.identifier,
            enabled: e.enabled,
            frame: e.frame,
        })
        .collect()
}

const DEVICE_CHANGED: &str = "The device changed. Start the review again.";

struct BrowserTarget<'a> {
    value: &'a str,
    current: crate::device::ReviewCheck,
}

fn verify_registration(target: &Option<BrowserTarget<'_>>) -> Result<(), String> {
    if target.as_ref().is_some_and(|target| !(target.current)()) {
        return Err(DEVICE_CHANGED.into());
    }
    Ok(())
}

/// Captures the current screen for a new review. Keep the refs private until the save succeeds.
async fn capture_screen_context(
    host: &ToolHost,
    device: &DeviceDescriptor,
    owner: &RefOwner,
    include_elements: bool,
    registration: &Option<BrowserTarget<'_>>,
) -> Result<(ReviewScreenDraft, Option<ReviewSnapshot>, Option<String>), ToolFailure> {
    let check = || verify_registration(registration).map_err(ToolFailure::Failed);
    let raw_session = if let Some(target) = registration {
        let session = host
            .registry
            .registered_session(&device.id, target.value)
            .await
            .map_err(|_| ToolFailure::Failed(DEVICE_CHANGED.into()))?;
        check()?;
        if session.device().id != device.id || session.device().kind != device.kind {
            return Err(ToolFailure::Failed(DEVICE_CHANGED.into()));
        }
        session
    } else if let Ok(session) = host.registry.session(&device.id).await {
        session
    } else {
        return Ok((
            ReviewScreenDraft {
                title: None,
                bundle_id: None,
                size: Size::default(),
                scale: 1.0,
                png_bytes: Vec::new(),
                elements: Vec::new(),
            },
            None,
            None,
        ));
    };
    let generation = raw_session.emulator_generation();
    let session = UprightSession::wrap(raw_session).await;
    check()?;
    let info = session.display_info();
    let mut size = info.map(|i| i.point_size()).unwrap_or_default();
    let scale = info.map(|i| i.scale).filter(|&s| s > 0.0).unwrap_or(1.0);

    let png_bytes = session
        .screenshot(ScreenshotRequest::new(
            ImageFormat::Png,
            ImageResolution::Native,
        ))
        .await
        .map(|s| s.data)
        .unwrap_or_default();

    check()?;
    let (title, bundle_id) = match session.foreground_app().await {
        Ok(Some(app)) => (Some(app.name), Some(app.bundle_id)),
        _ => (None, None),
    };

    check()?;
    let mut elements = Vec::new();
    let mut frozen = None;
    if include_elements && let Ok(tree) = session.ui_tree().await {
        check()?;
        let (draft, snapshot) = host.ax_refs.review(&device.id, owner, tree);
        if size.width <= 0.0 || size.height <= 0.0 {
            size = Size::new(snapshot.screen.width, snapshot.screen.height);
        }
        elements = anchors(snapshot);
        frozen = Some(draft);
    }

    check()?;
    Ok((
        ReviewScreenDraft {
            title,
            bundle_id,
            size,
            scale,
            png_bytes,
            elements,
        },
        frozen,
        generation,
    ))
}
