//! Formats saved reviews for agents (Markdown, JSON, and MCP tool output with attached images)
//! and for copy-paste prompts outside MCP.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use crate::review::model::{
    AnnotationShape, ElementAnchor, NoteStatus, PendingReviewInfo, Review, ReviewContextOptions,
    ReviewNote, ReviewOutcome, ReviewSummary,
};
use crate::tools::{Content, ToolOutput};
use crate::ui::format as ui_format;

/// Maximum number of inline PNG images attached to one MCP response so payloads stay bounded.
const MAX_INLINE_IMAGES: usize = 8;

/// Formats a review as compact, scannable Markdown for agents.
pub fn format_markdown(review: &Review, folder: &Path) -> String {
    let mut out = String::new();
    let note_word = if review.notes.len() == 1 {
        "note"
    } else {
        "notes"
    };
    let screen_word = if review.screens.len() == 1 {
        "screen"
    } else {
        "screens"
    };
    let _ = writeln!(
        out,
        "Review {} · {} ({}) · {} {note_word} on {} {screen_word}",
        review.id,
        review.device_name,
        review.device_kind,
        review.notes.len(),
        review.screens.len()
    );
    if let Some(prompt) = review.prompt.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = writeln!(out, "prompt: {}", ui_format::q(prompt));
    }
    let context = review.context;
    if context.include_screenshot || context.include_crops {
        let _ = writeln!(out, "folder: {}", folder.display());
    }

    if context.include_screenshot && !review.screens.is_empty() {
        let images: Vec<String> = review
            .screens
            .iter()
            .flat_map(|screen| {
                let mut files = vec![screen.image_file.clone()];
                if let Some(marked) = &screen.marked_image_file {
                    files.push(marked.clone());
                }
                files
            })
            .collect();
        let _ = writeln!(out, "images: {}", images.join(", "));
    }

    if review.notes.is_empty() {
        let _ = writeln!(out);
        match review.outcome {
            ReviewOutcome::Approved => {
                let _ = writeln!(out, "Approved with no notes.");
            }
            ReviewOutcome::Declined => {
                let _ = writeln!(out, "Review declined.");
            }
            _ => {
                let _ = writeln!(out, "No notes recorded.");
            }
        }
        return out.trim_end().to_owned();
    }

    for screen in &review.screens {
        let screen_notes: Vec<&ReviewNote> = review
            .notes
            .iter()
            .filter(|n| n.screen_index == screen.index)
            .collect();
        if screen_notes.is_empty() {
            continue;
        }
        let _ = writeln!(out);
        let heading = match &screen.title {
            Some(title) if !title.trim().is_empty() => format!("Screen {} · {title}", screen.index),
            _ => format!("Screen {}", screen.index),
        };
        let _ = writeln!(
            out,
            "{heading} ({}×{} pt)",
            ui_format::number(screen.size.width),
            ui_format::number(screen.size.height)
        );
        for note in screen_notes {
            write_note_markdown(&mut out, note, context);
        }
    }

    // Any notes whose screen_index doesn't match a screen record (defensive).
    let orphan_notes: Vec<&ReviewNote> = review
        .notes
        .iter()
        .filter(|n| !review.screens.iter().any(|s| s.index == n.screen_index))
        .collect();
    if !orphan_notes.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Other notes");
        for note in orphan_notes {
            write_note_markdown(&mut out, note, context);
        }
    }

    if context.include_network
        && let Some(network) = review
            .network_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    {
        let _ = writeln!(out);
        let _ = writeln!(out, "Recent network:\n{network}");
    }
    if context.include_logs
        && let Some(logs) = review
            .logs_summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    {
        let _ = writeln!(out);
        let _ = writeln!(out, "Recent logs:\n{logs}");
    }

    let open = review.open_note_count();
    if open > 0 {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Close each note when fixed with resolve_note: review \"{}\", the note's number and a summary of the fix.",
            review.id
        );
    }

    out.trim_end().to_owned()
}

fn write_note_markdown(out: &mut String, note: &ReviewNote, context: ReviewContextOptions) {
    let include_elements = context.include_elements;
    let badge = ReviewNote::circled_number(note.number);
    let kind = note.kind.as_str();
    let status_tag = match note.status {
        NoteStatus::Open => "",
        NoteStatus::Resolved => " [resolved]",
        NoteStatus::Accepted => " [accepted]",
        NoteStatus::NeedsUser => " [needs user]",
    };

    let mut header_parts = Vec::new();
    if include_elements && !note.elements.is_empty() {
        header_parts.push(format_element_anchor(&note.elements[0]));
    } else if let Some(bounds) = note.bounding_box() {
        header_parts.push(ui_format::frame(bounds));
    }
    let _ = writeln!(
        out,
        "{badge} {kind:<8}{status_tag} {}",
        header_parts.join(" ")
    );

    if include_elements && note.elements.len() > 1 {
        for element in &note.elements[1..] {
            let _ = writeln!(out, "           {}", format_element_anchor(element));
        }
    }

    let mut meta = Vec::new();
    if let Some(bounds) = note.bounding_box()
        && include_elements
        && !note.elements.is_empty()
    {
        meta.push(ui_format::frame(bounds));
    }
    if note
        .shapes
        .iter()
        .any(|s| matches!(s, AnnotationShape::Freehand { .. }))
    {
        meta.push("(freehand)".into());
    } else if note
        .shapes
        .iter()
        .any(|s| matches!(s, AnnotationShape::Arrow { .. }))
    {
        meta.push("(arrow)".into());
    }
    if !note.linked_notes.is_empty() {
        let refs: Vec<String> = note
            .linked_notes
            .iter()
            .map(|n| ReviewNote::circled_number(*n))
            .collect();
        meta.push(format!("linked: {}", refs.join(", ")));
    }
    if context.include_crops
        && let Some(crop) = &note.crop_file
    {
        meta.push(format!("crop: {crop}"));
    }
    if !meta.is_empty() {
        let _ = writeln!(out, "     {}", meta.join("  "));
    }

    for req in note.network.iter().filter(|_| context.include_network) {
        let status = req.status.map(|s| format!(" → {s}")).unwrap_or_default();
        let extra = req
            .summary
            .as_deref()
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "     network: {} {}{status} [req {}]{extra}",
            req.method, req.url, req.request_id
        );
    }

    if !note.text.trim().is_empty() {
        let _ = writeln!(out, "     {}", ui_format::q(note.text.trim()));
    }

    if let Some(resolution) = &note.resolution {
        let label = if resolution.needs_user {
            "needs user"
        } else {
            "resolution"
        };
        let after = resolution
            .after_crop_file
            .as_deref()
            .filter(|_| context.include_crops)
            .map(|f| format!(" (after: {f})"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "     {label}: {}{after}",
            ui_format::q(&resolution.summary)
        );
    }
}

fn format_element_anchor(element: &ElementAnchor) -> String {
    let mut parts = Vec::new();
    if let Some(reference) = &element.reference {
        parts.push(reference.clone());
    }
    parts.push(element.role.clone());
    if let Some(label) = element.label.as_deref().filter(|s| !s.is_empty()) {
        parts.push(ui_format::q(label));
    }
    if let Some(value) = element.value.as_deref().filter(|s| !s.is_empty()) {
        parts.push(format!("value={}", ui_format::q(value)));
    }
    if let Some(id) = element.identifier.as_deref().filter(|s| !s.is_empty()) {
        parts.push(format!("id={}", ui_format::q(id)));
    }
    if !element.enabled {
        parts.push("disabled".into());
    }
    parts.join(" ")
}

/// Formats a standalone prompt suitable for pasting into any external AI chat or coding agent.
pub fn format_copy_prompt(review: &Review, folder: &Path) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Please address the visual review notes from Tether below.\n"
    );
    out.push_str(&format_markdown(review, folder));
    let mut paths = Vec::new();
    for screen in review
        .screens
        .iter()
        .filter(|_| review.context.include_screenshot)
    {
        if let Some(marked) = &screen.marked_image_file {
            paths.push(folder.join(marked).display().to_string());
        } else {
            paths.push(folder.join(&screen.image_file).display().to_string());
        }
    }
    for note in review.notes.iter().filter(|_| review.context.include_crops) {
        if let Some(crop) = &note.crop_file {
            paths.push(folder.join(crop).display().to_string());
        }
    }
    if !paths.is_empty() {
        let _ = writeln!(out, "\n\nAttached image files:");
        for path in paths {
            let _ = writeln!(out, "- {path}");
        }
    }
    out
}

/// Formats a review as structured JSON with absolute file paths for images and crops.
pub fn format_json(review: &Review, folder: &Path) -> Value {
    let context = review.context;
    let path = |file: &str| folder.join(file).to_string_lossy().into_owned();
    let screens: Vec<Value> = review
        .screens
        .iter()
        .map(|s| {
            let image = context.include_screenshot.then_some(s.image_file.as_str());
            let marked = s
                .marked_image_file
                .as_deref()
                .filter(|_| context.include_screenshot);
            json!({
                "index": s.index,
                "title": s.title,
                "bundleId": s.bundle_id,
                "size": s.size,
                "scale": s.scale,
                "capturedAt": s.captured_at,
                "imageFile": image,
                "imagePath": image.map(path),
                "markedImageFile": marked,
                "markedImagePath": marked.map(path),
                "elements": if review.context.include_elements { &s.elements[..] } else { &[] },
            })
        })
        .collect();

    let notes: Vec<Value> = review
        .notes
        .iter()
        .map(|n| {
            let crop = n.crop_file.as_deref().filter(|_| context.include_crops);
            let after = n
                .resolution
                .as_ref()
                .and_then(|r| r.after_crop_file.as_deref())
                .filter(|_| context.include_crops);
            json!({
                "number": n.number,
                "screenIndex": n.screen_index,
                "kind": n.kind,
                "text": n.text,
                "shapes": n.shapes,
                "elements": if review.context.include_elements { &n.elements[..] } else { &[] },
                "linkedNotes": n.linked_notes,
                "network": if context.include_network { &n.network[..] } else { &[] },
                "cropRect": n.crop_rect.filter(|_| context.include_crops),
                "cropFile": crop,
                "cropPath": crop.map(path),
                "status": n.status,
                "resolution": n.resolution.as_ref().map(|r| json!({
                    "summary": r.summary,
                    "resolvedAt": r.resolved_at,
                    "resolvedBy": r.resolved_by,
                    "needsUser": r.needs_user,
                    "afterCropFile": after,
                    "afterCropPath": after.map(path),
                })),
            })
        })
        .collect();

    json!({
        "id": review.id,
        "editToken": review.edit_token(),
        "folder": (context.include_screenshot || context.include_crops).then(|| folder.to_string_lossy()),
        "deviceId": review.device_id,
        "deviceName": review.device_name,
        "deviceKind": review.device_kind,
        "requestedBy": review.requested_by,
        "prompt": review.prompt,
        "createdAt": review.created_at,
        "updatedAt": review.updated_at,
        "outcome": review.outcome,
        "context": review.context,
        "screens": screens,
        "notes": notes,
        "networkSummary": review.network_summary.as_deref().filter(|_| context.include_network),
        "logsSummary": review.logs_summary.as_deref().filter(|_| context.include_logs),
    })
}

/// Builds the MCP [`ToolOutput`] for `request_review` or `get_review`, optionally attaching the
/// marked screenshot and per-note crop PNGs inline.
pub fn build_review_tool_output(
    review: &Review,
    folder: &Path,
    as_json: bool,
    include_images: bool,
) -> ToolOutput {
    build_review_tool_output_with(review, folder, as_json, include_images, false, false)
}

/// Variant of [`build_review_tool_output`] with explicit control over whether screen images are
/// raw (`screen-N.png`, used when reopening a saved review for editing in the browser) or marked,
/// and whether per-note crops should be skipped (`screens_only`, used for list thumbnails).
pub fn build_review_tool_output_with(
    review: &Review,
    folder: &Path,
    as_json: bool,
    include_images: bool,
    raw_screens: bool,
    screens_only: bool,
) -> ToolOutput {
    let mut inline_files: Vec<String> = Vec::new();
    let mut inline_blobs: Vec<Vec<u8>> = Vec::new();

    if include_images {
        let mut push_file = |file: &str| {
            if inline_blobs.len() >= MAX_INLINE_IMAGES {
                return;
            }
            if let Ok(bytes) = std::fs::read(folder.join(file))
                && !bytes.is_empty()
            {
                inline_files.push(file.to_owned());
                inline_blobs.push(bytes);
            }
        };

        if review.context.include_screenshot {
            for screen in &review.screens {
                let file = if raw_screens {
                    screen.image_file.as_str()
                } else {
                    screen
                        .marked_image_file
                        .as_deref()
                        .unwrap_or(&screen.image_file)
                };
                push_file(file);
            }
        }
        if !screens_only && !raw_screens && review.context.include_crops {
            for note in &review.notes {
                if let Some(crop) = &note.crop_file {
                    push_file(crop);
                }
                if let Some(after) = note
                    .resolution
                    .as_ref()
                    .and_then(|r| r.after_crop_file.as_deref())
                {
                    push_file(after);
                }
            }
        }
    }

    let text = if as_json {
        let mut value = format_json(review, folder);
        if !inline_files.is_empty()
            && let Some(obj) = value.as_object_mut()
        {
            obj.insert("inlineImages".into(), json!(inline_files));
        }
        value.to_string()
    } else {
        format_markdown(review, folder)
    };
    let mut content = vec![Content::Text(text)];
    for bytes in inline_blobs {
        content.push(Content::Image {
            data: bytes,
            mime_type: "image/png",
        });
    }

    let summary = if review.notes.is_empty() {
        format!("Review {}: {}", review.id, review.outcome.as_str())
    } else {
        let note_word = if review.notes.len() == 1 {
            "note"
        } else {
            "notes"
        };
        format!("Review {}: {} {note_word}", review.id, review.notes.len())
    };

    ToolOutput {
        content,
        summary: Some(summary),
        is_error: false,
    }
}

/// Formats `list_reviews` as human-readable lines.
pub fn format_list_text(reviews: &[ReviewSummary], pending: &[PendingReviewInfo]) -> String {
    let mut lines = Vec::new();
    for req in pending {
        let who = req.client_name.as_deref().unwrap_or("An agent");
        lines.push(format!(
            "pending {} · {} · {} asked: {}",
            req.id,
            req.device_name,
            who,
            ui_format::q(&req.message)
        ));
    }
    if reviews.is_empty() && lines.is_empty() {
        return "No reviews found.".into();
    }
    for review in reviews {
        let mut counts = format!("{} notes", review.note_count);
        if review.note_count == 1 {
            counts = "1 note".into();
        }
        let mut detail = Vec::new();
        if review.open_notes > 0 {
            detail.push(format!("{} open", review.open_notes));
        }
        if review.resolved_notes > 0 {
            detail.push(format!("{} resolved", review.resolved_notes));
        }
        if review.accepted_notes > 0 {
            detail.push(format!("{} accepted", review.accepted_notes));
        }
        let breakdown = if detail.is_empty() {
            review.outcome.as_str().to_owned()
        } else {
            detail.join(", ")
        };
        let prompt = review
            .prompt
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!(" · {}", ui_format::q(s)))
            .unwrap_or_default();
        lines.push(format!(
            "{} · {} ({}) · {counts} ({breakdown}){prompt}",
            review.id, review.device_name, review.device_kind
        ));
    }
    lines.join("\n")
}

/// Formats `list_reviews` as JSON.
pub fn format_list_json(reviews: &[ReviewSummary], pending: &[PendingReviewInfo]) -> Value {
    json!({
        "reviews": reviews,
        "pending": pending,
    })
}
