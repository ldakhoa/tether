//! Data types for visual reviews, annotations, element anchors, and note resolutions.

use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::model::{Point, Rect, Size};

/// The default annotation stroke color (Apple system red).
pub const DEFAULT_COLOR: &str = "#ff3b30";

/// Classification of a review note, helping agents prioritize fixes vs answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteKind {
    Bug,
    #[default]
    Change,
    Question,
}

impl NoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Change => "change",
            Self::Question => "question",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bug" => Some(Self::Bug),
            "change" => Some(Self::Change),
            "question" => Some(Self::Question),
            _ => None,
        }
    }
}

/// Lifecycle state of one note inside a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteStatus {
    #[default]
    Open,
    /// The agent reported a fix or answer and optionally captured an after-crop.
    Resolved,
    /// The person verified the fix and accepted it.
    Accepted,
    /// The agent cannot finish without the person (sign-in, Face ID, payment, etc.).
    NeedsUser,
}

impl NoteStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Accepted => "accepted",
            Self::NeedsUser => "needsUser",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "open" => Some(Self::Open),
            "resolved" => Some(Self::Resolved),
            "accepted" => Some(Self::Accepted),
            "needsuser" | "needs_user" => Some(Self::NeedsUser),
            _ => None,
        }
    }
}

/// One vector annotation drawn over a frozen screen, in upright device points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AnnotationShape {
    Rect {
        frame: Rect,
        #[serde(default = "default_color")]
        color: String,
    },
    Arrow {
        from: Point,
        to: Point,
        #[serde(default = "default_color")]
        color: String,
    },
    Freehand {
        points: Vec<Point>,
        #[serde(default = "default_color")]
        color: String,
    },
    Text {
        at: Point,
        text: String,
        #[serde(default = "default_color")]
        color: String,
    },
}

fn default_color() -> String {
    DEFAULT_COLOR.to_owned()
}

impl AnnotationShape {
    pub fn color(&self) -> &str {
        match self {
            Self::Rect { color, .. }
            | Self::Arrow { color, .. }
            | Self::Freehand { color, .. }
            | Self::Text { color, .. } => color,
        }
    }

    /// The axis-aligned bounding rectangle of this shape in upright device points.
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            Self::Rect { frame, .. } => Some(normalize_rect(*frame)),
            Self::Arrow { from, to, .. } => Some(rect_from_points(&[*from, *to])),
            Self::Freehand { points, .. } => {
                if points.is_empty() {
                    None
                } else {
                    Some(rect_from_points(points))
                }
            }
            Self::Text { at, .. } => Some(Rect::new(at.x, at.y, 1.0, 1.0)),
        }
    }

    /// A good position for a numbered badge attached to this shape.
    pub fn anchor_point(&self) -> Option<Point> {
        match self {
            Self::Rect { frame, .. } => {
                let r = normalize_rect(*frame);
                Some(Point::new(r.x, r.y))
            }
            Self::Arrow { from, .. } => Some(*from),
            Self::Freehand { points, .. } => points.first().copied(),
            Self::Text { at, .. } => Some(*at),
        }
    }

    /// Short human label describing how the region was marked.
    pub fn style_label(&self) -> &'static str {
        match self {
            Self::Rect { .. } => "rect",
            Self::Arrow { .. } => "arrow",
            Self::Freehand { .. } => "freehand",
            Self::Text { .. } => "text",
        }
    }
}

/// An accessibility element captured at freeze time and anchored to a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementAnchor {
    /// Accessibility ref issued by `ax_refs`, e.g. `"@e9"`, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub frame: Rect,
}

impl ElementAnchor {
    /// Match across a JSON round trip, which can change the last digit of a coordinate.
    pub(crate) fn same_element(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let same = |a: &Option<String>, b: &Option<String>| {
            a.as_deref().unwrap_or_default() == b.as_deref().unwrap_or_default()
        };
        self.role == other.role
            && same(&self.label, &other.label)
            && same(&self.identifier, &other.identifier)
            && same(&self.value, &other.value)
            && near(self.frame.x, other.frame.x)
            && near(self.frame.y, other.frame.y)
            && near(self.frame.width, other.frame.width)
            && near(self.frame.height, other.frame.height)
    }
}

fn default_true() -> bool {
    true
}

/// A captured HTTP request attached to a note for backend/data context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAttachment {
    pub request_id: String,
    pub method: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// How an agent resolved or responded to a review note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteResolution {
    pub summary: String,
    pub resolved_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
    #[serde(default)]
    pub needs_user: bool,
    /// Relative filename inside the review directory, e.g. `"note-1-after.png"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_crop_file: Option<String>,
}

/// One numbered review note on a frozen screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNote {
    /// 1-based number unique within the review (rendered as ①②③).
    pub number: u32,
    /// 1-based index of the screen this note belongs to.
    pub screen_index: u32,
    #[serde(default)]
    pub kind: NoteKind,
    pub text: String,
    #[serde(default)]
    pub shapes: Vec<AnnotationShape>,
    #[serde(default)]
    pub elements: Vec<ElementAnchor>,
    /// Numbers of other notes this note references (e.g. "same as #2").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_notes: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<NetworkAttachment>,
    /// Upright device points region used to generate `crop_file` and any later `after_crop_file`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop_rect: Option<Rect>,
    /// Relative filename inside the review directory, e.g. `"note-1.png"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop_file: Option<String>,
    #[serde(default)]
    pub status: NoteStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<NoteResolution>,
}

impl ReviewNote {
    /// Union of all shape bounds and anchored element frames, in upright device points.
    pub fn bounding_box(&self) -> Option<Rect> {
        let mut union: Option<Rect> = None;
        for shape in &self.shapes {
            if let Some(bounds) = shape.bounds() {
                union = Some(match union {
                    Some(existing) => union_rect(existing, bounds),
                    None => bounds,
                });
            }
        }
        for element in &self.elements {
            if element.frame.width > 0.0 && element.frame.height > 0.0 {
                let bounds = normalize_rect(element.frame);
                union = Some(match union {
                    Some(existing) => union_rect(existing, bounds),
                    None => bounds,
                });
            }
        }
        union
    }

    /// Primary color of the note's shapes (defaults to [`DEFAULT_COLOR`]).
    pub fn color(&self) -> &str {
        self.shapes
            .first()
            .map(AnnotationShape::color)
            .unwrap_or(DEFAULT_COLOR)
    }

    /// Circled numeral `①`..`⑳`, falling back to `#21` past 20.
    pub fn circled_number(n: u32) -> String {
        if (1..=20).contains(&n) {
            let code = 0x2460 + (n - 1);
            if let Some(ch) = char::from_u32(code) {
                return ch.to_string();
            }
        }
        format!("#{n}")
    }
}

/// One frozen screen captured during a review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewScreen {
    /// 1-based screen index inside the review.
    pub index: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    pub size: Size,
    pub scale: f64,
    pub captured_at: String,
    /// Relative filename of the raw PNG, e.g. `"screen-1.png"`.
    pub image_file: String,
    /// Relative filename of the marked PNG, e.g. `"screen-1-marked.png"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marked_image_file: Option<String>,
    /// Accessibility elements captured when the screen was frozen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<ElementAnchor>,
}

/// Which context artefacts the person chose to send with the review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewContextOptions {
    #[serde(default = "default_true")]
    pub include_screenshot: bool,
    #[serde(default = "default_true")]
    pub include_crops: bool,
    #[serde(default = "default_true")]
    pub include_elements: bool,
    #[serde(default)]
    pub include_network: bool,
    #[serde(default)]
    pub include_logs: bool,
}

impl Default for ReviewContextOptions {
    fn default() -> Self {
        Self {
            include_screenshot: true,
            include_crops: true,
            include_elements: true,
            include_network: false,
            include_logs: false,
        }
    }
}

/// How the review ended when submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewOutcome {
    Approved,
    #[default]
    Submitted,
    Declined,
    Cancelled,
}

impl ReviewOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Submitted => "submitted",
            Self::Declined => "declined",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A saved visual review with its frozen screens, notes, and context snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    /// A local edit token. IDs are reusable and timestamps only have second precision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Kept in local history only. An AVD name may refer to a later emulator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_generation: Option<String>,
    pub device_id: String,
    pub device_name: String,
    pub device_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub outcome: ReviewOutcome,
    #[serde(default)]
    pub context: ReviewContextOptions,
    #[serde(default)]
    pub screens: Vec<ReviewScreen>,
    #[serde(default)]
    pub notes: Vec<ReviewNote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs_summary: Option<String>,
}

impl Review {
    /// Compare the version a browser opened without disclosing the local revision.
    /// A restart invalidates open editors. This checks freshness only, never access.
    pub fn edit_token(&self) -> String {
        static VERSIONS: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let version = VERSIONS.hash_one((
            &self.id,
            &self.device_id,
            &self.created_at,
            &self.updated_at,
            &self.revision,
        ));
        format!("{version:016x}")
    }

    /// Encode the local editor's full record together with the version sent in the list.
    /// The version is only valid for this process, so it stays out of review.json.
    pub fn editor_json(&self) -> serde_json::Result<String> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct EditorRecord<'a> {
            #[serde(flatten)]
            review: &'a Review,
            edit_token: String,
        }
        serde_json::to_string(&EditorRecord {
            review: self,
            edit_token: self.edit_token(),
        })
    }

    pub fn open_note_count(&self) -> usize {
        self.notes
            .iter()
            .filter(|n| matches!(n.status, NoteStatus::Open | NoteStatus::NeedsUser))
            .count()
    }

    pub fn resolved_note_count(&self) -> usize {
        self.notes
            .iter()
            .filter(|n| n.status == NoteStatus::Resolved)
            .count()
    }

    pub fn accepted_note_count(&self) -> usize {
        self.notes
            .iter()
            .filter(|n| n.status == NoteStatus::Accepted)
            .count()
    }

    pub fn summary(&self) -> ReviewSummary {
        let first_screen_file = self.screens.first().and_then(|s| {
            s.marked_image_file
                .clone()
                .or_else(|| (!s.image_file.is_empty()).then(|| s.image_file.clone()))
        });
        let preview_text = self
            .notes
            .iter()
            .find_map(|n| {
                let t = n.text.trim();
                (!t.is_empty()).then(|| t.to_owned())
            })
            .or_else(|| {
                self.screens.first().and_then(|s| {
                    s.title
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned)
                })
            })
            .or_else(|| {
                if !self.context.include_elements {
                    return None;
                }
                self.notes.iter().find_map(|n| {
                    n.elements.first().and_then(|el| {
                        el.label
                            .as_deref()
                            .or(el.identifier.as_deref())
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                            .map(str::to_owned)
                    })
                })
            });
        ReviewSummary {
            id: self.id.clone(),
            edit_token: self.edit_token(),
            device_id: self.device_id.clone(),
            device_name: self.device_name.clone(),
            device_kind: self.device_kind.clone(),
            requested_by: self.requested_by.clone(),
            prompt: self.prompt.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            outcome: self.outcome,
            screen_count: self.screens.len(),
            note_count: self.notes.len(),
            open_notes: self.open_note_count(),
            resolved_notes: self.resolved_note_count(),
            accepted_notes: self.accepted_note_count(),
            first_screen_file,
            preview_text,
        }
    }
}

/// Lightweight metadata returned by `list_reviews`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSummary {
    pub id: String,
    #[serde(default)]
    pub edit_token: String,
    pub device_id: String,
    pub device_name: String,
    pub device_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub outcome: ReviewOutcome,
    pub screen_count: usize,
    pub note_count: usize,
    pub open_notes: usize,
    pub resolved_notes: usize,
    pub accepted_notes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_screen_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_text: Option<String>,
}

/// Information about a currently waiting `request_review` call, visible to both Mac UI and paired
/// browsers so either surface can answer it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReviewInfo {
    pub id: String,
    pub device_id: String,
    pub device_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    pub message: String,
    pub created_at: String,
}

/// Draft screen submitted before the store assigns filenames and generates marked/crop PNGs.
#[derive(Debug, Clone)]
pub struct ReviewScreenDraft {
    pub title: Option<String>,
    pub bundle_id: Option<String>,
    pub size: Size,
    pub scale: f64,
    pub png_bytes: Vec<u8>,
    pub elements: Vec<ElementAnchor>,
}

/// Draft note submitted before the store computes crops and persists `review.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewNoteDraft {
    pub number: u32,
    pub screen_index: u32,
    pub kind: NoteKind,
    pub text: String,
    pub shapes: Vec<AnnotationShape>,
    pub elements: Vec<ElementAnchor>,
    pub linked_notes: Vec<u32>,
    pub network: Vec<NetworkAttachment>,
}

/// Unsaved review submitted from the Mac app, paired browser, or `save_review`.
#[derive(Debug, Clone)]
pub struct ReviewDraft {
    pub expected_revision: Option<String>,
    pub device_generation: Option<String>,
    pub device_id: String,
    pub device_name: String,
    pub device_kind: String,
    pub requested_by: Option<String>,
    pub prompt: Option<String>,
    pub outcome: ReviewOutcome,
    pub context: ReviewContextOptions,
    pub screens: Vec<ReviewScreenDraft>,
    pub notes: Vec<ReviewNoteDraft>,
    pub network_summary: Option<String>,
    pub logs_summary: Option<String>,
}

pub(crate) fn normalize_rect(r: Rect) -> Rect {
    let x = if r.width < 0.0 { r.x + r.width } else { r.x };
    let y = if r.height < 0.0 { r.y + r.height } else { r.y };
    Rect::new(x, y, r.width.abs(), r.height.abs())
}

pub(crate) fn union_rect(a: Rect, b: Rect) -> Rect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = (a.x + a.width).max(b.x + b.width);
    let max_y = (a.y + a.height).max(b.y + b.height);
    Rect::new(
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    )
}

fn rect_from_points(points: &[Point]) -> Rect {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in points {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    if !min_x.is_finite() {
        return Rect::default();
    }
    Rect::new(
        min_x,
        min_y,
        (max_x - min_x).max(1.0),
        (max_y - min_y).max(1.0),
    )
}
